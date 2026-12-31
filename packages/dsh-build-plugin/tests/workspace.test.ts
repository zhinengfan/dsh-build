import assert from 'node:assert/strict';
import { mkdir, mkdtemp, realpath, rm, symlink, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test, type TestContext } from 'node:test';
import type { Context, Logger } from '@deepseek-ai/cordis';
import type { AgentHandle } from '@deepseek-ai/dsh-agent';
import type { RuntimeState } from '../src/runtime/state.js';
import { checkDirectories, WorkspaceHost, type WorkspaceReview } from '../src/runtime/workspace.js';
import { openWorkspace, releaseWorkspace, runWorkspaceAction } from '../src/runtime/workspace-panel.js';
import type { PluginConfig, TuiAction } from '../src/types.js';

const resources = (...paths: string[]) => paths.map(path => ({ kind: 'dir' as const, path }));
type Frame = WorkspaceReview & { status: string; snapshotId: number; revision: number; canSave: boolean };
type Action = Extract<TuiAction, { type: 'workspace' }>;

async function fixture(t: TestContext) {
  const root = await realpath(await mkdtemp(join(tmpdir(), 'workspace-')));
  t.after(() => rm(root, { recursive: true, force: true }));
  const [main, extra, other, nested] = ['main', 'extra', 'other', 'main/sub'].map(dir => join(root, dir)) as
    [string, string, string, string];
  await Promise.all([nested, extra, other].map(path => mkdir(path, { recursive: true })));
  const missing = join(root, 'gone');
  const alias = join(root, 'alias');
  await symlink(extra, alias, 'dir');
  const history = { id: 'active', header: { cwd: root, id: 'active', parentSession: 'parent' } };
  const owner = {
    id: 'one', title: 'Shop', sessionIds: ['active', 'cold'], defaultEnvironmentId: 'env-one',
    async attachSession(id: string) { this.sessionIds.push(id); },
  };
  const twin = { ...owner, id: 'two', sessionIds: ['parent'], defaultEnvironmentId: 'env-two' };
  const env = { id: 'env-one', updatedAt: 'same-time', resources: resources(main, extra, missing) };
  const second = { ...env, id: 'env-two' };
  const writes: { id: string; table: typeof env.resources }[] = [];
  const store = {
    get: (id: string) => [env, second].find(e => e.id === id),
    async setResources(id: string, table: typeof env.resources) {
      writes.push({ id, table });
      store.get(id)!.resources = table;
    },
  };
  const registry = {
    environments: store,
    list: () => [twin, owner],
    get: (id: string) => [twin, owner].find(w => w.id === id),
    resolveBySession: (id: string) => [twin, owner].find(w => w.sessionIds.includes(id)),
    resolveByPath: () => { throw new Error('membership cannot come from a path'); },
  };
  const services: Record<string, unknown> = {
    workspaceRegistry: registry,
    terminalController: { list: (id: string) => id === 'cold' ? [
      { id: 'terminal-1', title: 'Shell', state: 'running' }, { id: 'old', state: 'exited' },
    ] : [] },
    workingDirectory: { get: () => nested },
    sandboxPolicy: { resolve: () => ({ mode: 'read-only' }) },
  };
  const ctx = { get: (key: string) => services[key] } as unknown as Context;
  const window = { sessionId: 'active', instance: 'instance', generation: 3 };
  const frames: Frame[] = [];
  const state = {
    activeSessionId: 'active', deliveredWindow: window, tuiReady: true,
    liveSessions: new Map([['active', { ...window, session: history }]]),
    native: { pushEvents(events: { payload: Frame }[]) { frames.push(...events.map(e => e.payload)); } },
  } as unknown as RuntimeState;
  const host = new WorkspaceHost(ctx, state);
  const before = (await host.listWorkspaces()).actual;
  const next = (await checkDirectories(before, [extra, main, missing, other])).directories;
  function dispatch(scope: Action['scope'], revision: number, values: Partial<Action['values']> = {}, patch: Partial<Action> = {}) {
    return runWorkspaceAction(ctx, {} as PluginConfig, state, { warn: assert.fail } as unknown as Logger, {
      type: 'workspace', origin: { ...window, pane: 'main' }, snapshotId: frames[0]!.snapshotId,
      revision, rowId: owner.id, scope, values: { scopeRevision: 0, ...values }, ...patch,
    });
  }
  return { root, main, extra, other, nested, missing, alias, owner, twin, store, env, writes,
    registry, services, ctx, window, state, host, before, next, frames, dispatch };
}

test('direct workspace identity survives identical titles and paths, independent of the viewed workspace', async t => {
  const { host, before, twin, main, root, nested, owner, services, registry } = await fixture(t);
  assert.equal(before.id, owner.id);
  assert.deepEqual(before.affectedSessionIds, ['active', 'cold']);
  assert.deepEqual(before.processes, ['Shell · terminal-1']);
  assert.equal(before.terminalsUnknown, false);
  assert.ok(before.readOnly);
  assert.equal(before.unavailableReason, undefined);
  const other = await host.listWorkspaces(twin.id);
  assert.equal(other.actual.id, twin.id);
  assert.deepEqual(other.actual.directories, before.directories);
  assert.deepEqual(other.actual.processes, []);
  assert.deepEqual(other.actual.session, {
    sessionId: 'active', binding: 'bound', workspaceId: owner.id, workspaceName: owner.title,
    startDirectory: root, workingDirectory: nested, mainDirectory: main,
  });
  assert.equal((await host.describeSession('parent')).workspaceId, twin.id);
  services.terminalController = { list: () => { throw new Error('offline'); } };
  const missingTerminal = (await host.listWorkspaces()).actual;
  assert.equal(missingTerminal.terminalsUnknown, true);
  assert.equal(missingTerminal.revision, before.revision);
  owner.sessionIds = ['cold'];
  assert.equal((await host.describeSession('active')).binding, 'unbound');
  assert.equal((await host.listWorkspaces()).actual.session.workspaceId, undefined);
  registry.resolveBySession = () => { throw new Error('read refused'); };
  assert.equal((await host.describeSession('active')).binding, 'unknown');
  delete services.workspaceRegistry;
  const absent = await host.listWorkspaces();
  assert.equal(absent.actual.session.binding, 'unknown');
  assert.equal(absent.actual.unavailableReason, 'registry');
});

test('cold locations use only a current projection and release their read lease, even with a failed unit', async t => {
  const { ctx, state, host, main, other, services, owner } = await fixture(t);
  let disposed = 0;
  const meta = { registered: true, error: false, seq: 6 };
  services.sessionQuery = {
    observeSession: async (id: string) => ({
      cursor: 6, header: { id, cwd: main }, [Symbol.dispose]() { disposed++; },
      projections: { asOfSeq: 6, values: { workingDirectory: other }, meta: { workingDirectory: meta } },
    }),
  };
  const review = await new WorkspaceHost(ctx, state, { sessionId: 'cold' }).listWorkspaces();
  assert.equal(review.actual.session.startDirectory, main);
  assert.equal(review.actual.session.workingDirectory, other);
  assert.equal(review.actual.id, owner.id);
  meta.seq = 5;
  assert.equal((await host.describeSession('cold')).workingDirectory, undefined);
  meta.seq = 6;
  meta.error = true;
  assert.equal((await host.describeSession('cold')).workingDirectory, undefined);
  assert.equal(disposed, 3);
});

test('workspace reads the inspected live or cold policy, never the active session override', async t => {
  const { ctx, state, services } = await fixture(t);
  const host = new WorkspaceHost(ctx, state, { sessionId: 'cold' });
  const target = { id: 'cold', header: { id: 'cold' } };
  services.sessions = { get: () => target };
  services.sandboxPolicy = {
    defaultMode: 'workspace-write',
    resolve: ({ session }: { session: unknown }) => ({ mode: session === target ? 'workspace-write' : 'read-only' }),
  };
  const readOnly = async () => (await host.listWorkspaces()).actual.readOnly;
  assert.equal(await readOnly(), false);
  delete services.sessions;
  const meta = { registered: true, error: false, seq: 6 };
  const values: { sandboxMode: string | null } = { sandboxMode: 'read-only' };
  let disposed = 0;
  services.sessionQuery = {
    observeSession: async (id: string) => ({
      cursor: 6, header: { id }, [Symbol.dispose]() { disposed++; },
      projections: { asOfSeq: 6, values, meta: { sandboxMode: meta } },
    }),
  };
  assert.equal(await readOnly(), true);
  values.sandboxMode = 'danger-full-access';
  assert.equal(await readOnly(), false);
  values.sandboxMode = null;
  assert.equal(await readOnly(), false);
  meta.error = true;
  assert.equal(await readOnly(), true);
  meta.error = false;
  meta.seq = 5;
  assert.equal(await readOnly(), true);
  assert.equal(disposed, 5);
  delete services.sessionQuery;
  assert.equal(await readOnly(), true);
});

test('physical validation checks new entries, canonicalizes aliases and keeps missing stored paths in order', async t => {
  const { root, main, extra, nested, missing, alias, before } = await fixture(t);
  const file = join(root, 'file');
  await writeFile(file, 'regular file');
  assert.equal(before.directories[2]?.state, 'unavailable');
  for (const [paths, issue] of [
    [[], 'emptyList'], [['relative'], 'absolute'], [[main, file], 'missing'],
    [[main, join(root, 'unknown')], 'missing'], [[missing, main], 'missing'],
    [[main, main], 'duplicate'], [[main, extra, alias], 'duplicate'],
  ] as const) assert.equal((await checkDirectories(before, paths)).issue, issue);
  const checked = await checkDirectories(before, [main, nested, missing, alias]);
  assert.equal(checked.issue, undefined);
  assert.deepEqual(checked.directories.map(d => d.path), [main, nested, missing, extra]);
  assert.equal(checked.directories[2]?.state, 'unavailable');
});

test('before save, changing the environment, order, revision or affected sessions requires review with zero writes', async t => {
  const { host, before, next, owner, env, writes } = await fixture(t);
  const save = () => host.saveResources(owner.id, before, next);
  owner.defaultEnvironmentId = 'env-two';
  assert.equal((await save()).status, 'conflict');
  owner.defaultEnvironmentId = 'env-one';
  env.resources.reverse();
  assert.equal((await save()).status, 'conflict');
  env.resources.reverse();
  env.updatedAt = 'later';
  assert.equal((await save()).status, 'conflict');
  env.updatedAt = 'same-time';
  const pending = save();
  owner.sessionIds.push('new-binding');
  assert.equal((await pending).status, 'conflict');
  assert.equal(writes.length, 0);
});

test('a retargeted path or a stale view after inspection cannot authorize a write', async t => {
  const { main, other, host, ctx, state, owner, before, next, writes } = await fixture(t);
  let current = true;
  const saving = new WorkspaceHost(ctx, state, { current: () => current }).saveResources(owner.id, before, next);
  current = false;
  assert.equal((await saving).status, 'unavailable');
  await rm(other, { recursive: true });
  await symlink(join(main, 'sub'), other, 'dir');
  assert.equal((await host.saveResources(owner.id, before, next)).status, 'changed');
  assert.equal(writes.length, 0);
});

test('one ordered write is read back, including a retained missing directory, independent of file write permission', async t => {
  const { host, owner, before, next, writes, extra, main, missing, other, store } = await fixture(t);
  const result = await host.saveResources(owner.id, before, next);
  assert.equal(result.status, 'saved');
  assert.equal(result.review.actual.session.mainDirectory, extra);
  assert.deepEqual(result.review.actual.directories, next);
  assert.deepEqual(writes, [{ id: 'env-one', table: resources(extra, main, missing, other) }]);
  assert.equal((await host.saveResources(owner.id, result.review.actual, next)).status, 'verified');
  Reflect.deleteProperty(store, 'setResources');
  assert.equal((await host.listWorkspaces()).actual.unavailableReason, 'readonly');
  assert.equal((await host.saveResources(owner.id, result.review.actual, before.directories)).status, 'unavailable');
  assert.equal(writes.length, 1);
});

test('failures and a misleading success are judged by readback, including rejection after commit', async t => {
  const { host, owner, before, next, store } = await fixture(t);
  const save = () => host.saveResources(owner.id, before, next);
  const original = store.setResources;
  store.setResources = async () => { throw new Error('not written'); };
  assert.equal((await save()).status, 'failed');
  store.setResources = async () => {};
  assert.equal((await save()).status, 'failed');
  store.setResources = async (id, table) => {
    await original(id, table);
    throw new Error('reply lost');
  };
  const verified = await save();
  assert.equal(verified.status, 'verified');
  assert.deepEqual(verified.review.actual.directories, next);
});

test('timeout reads actual state first and excludes a second write even across panel instances', async t => {
  const { ctx, state, store, owner, before, next, host } = await fixture(t);
  const original = store.setResources;
  let finish!: () => void;
  let calls = 0;
  const blocked = new Promise<void>(resolve => { finish = resolve; });
  store.setResources = async (id, table) => {
    calls++;
    await blocked;
    await original(id, table);
  };
  const timed = new WorkspaceHost(ctx, state, { timeoutMs: 5 });
  try {
    const result = await timed.saveResources(owner.id, before, next);
    assert.equal(result.status, 'unknown');
    assert.deepEqual(result.review.actual.directories, before.directories);
    assert.equal(result.review.actual.unavailableReason, 'pending');
    assert.equal((await host.saveResources(owner.id, before, next)).status, 'unavailable');
    assert.equal(calls, 1);
  } finally {
    finish();
    await new Promise(resolve => setImmediate(resolve));
  }
  const actual = (await host.listWorkspaces()).actual;
  assert.equal(actual.unavailableReason, undefined);
  assert.deepEqual(actual.directories, next);
  assert.equal(calls, 1);
});

test('an unanswered write already visible on the host is verified at timeout without resending', async t => {
  const { ctx, state, store, owner, before, next, writes } = await fixture(t);
  const original = store.setResources;
  let release!: () => void;
  store.setResources = async (id, table) => {
    await original(id, table);
    await new Promise<void>(resolve => { release = resolve; });
  };
  try {
    const verified = await new WorkspaceHost(ctx, state, { timeoutMs: 5 }).saveResources(owner.id, before, next);
    assert.equal(verified.status, 'verified');
    assert.equal(verified.review.actual.unavailableReason, 'pending');
    assert.equal(writes.length, 1);
  } finally {
    release();
    await new Promise(resolve => setImmediate(resolve));
  }
});

test('explicit new sessions re-read the selected main, wait for direct attachment and verify it before release', async t => {
  const { ctx, state, twin, store, other, registry, owner } = await fixture(t);
  const order: string[] = [];
  store.get(twin.defaultEnvironmentId)!.resources = resources(other);
  const create = async (cwd: string) => {
    order.push(cwd);
    return {
      agent: { id: 'new', session: { id: 'new', header: { id: 'new', cwd } } },
      dispose: async () => { order.push('disposed'); },
    } as unknown as AgentHandle;
  };
  const host = new WorkspaceHost(ctx, state, { create });
  twin.attachSession = async id => {
    await new Promise(resolve => setImmediate(resolve));
    order.push('attached');
    twin.sessionIds.push(id);
  };
  const handle = await host.createIn(twin.id);
  order.push('released');
  assert.equal(registry.resolveBySession(handle.agent.id)?.id, twin.id);
  assert.equal(registry.resolveBySession('active')?.id, owner.id);
  assert.deepEqual(order, [other, 'attached', 'released']);
  twin.sessionIds = [];
  twin.attachSession = async () => {};
  await assert.rejects(host.createIn(twin.id), /unverified/);
  assert.equal(order.at(-1), 'disposed');
  await rm(other, { recursive: true });
  await assert.rejects(host.createIn(twin.id), /unavailable/);
  assert.equal(order.length, 5);
});

test('read-only environment resources still allow startup and a verified workspace attachment', async t => {
  const { ctx, state, twin, store, other, writes } = await fixture(t);
  store.get(twin.defaultEnvironmentId)!.resources = resources(other);
  Reflect.deleteProperty(store, 'setResources');
  const host = new WorkspaceHost(ctx, state, { create: async cwd => ({
    agent: { id: 'child', session: { id: 'child', header: { id: 'child', cwd } } },
    dispose: assert.fail,
  }) as unknown as AgentHandle });
  twin.attachSession = async id => { twin.sessionIds.push(id); };
  assert.equal(host.mainDirectory(twin.id), other);
  assert.equal((await host.createIn(twin.id)).agent.id, 'child');
  assert.ok(twin.sessionIds.includes('child'));
  assert.deepEqual(writes, []);
  store.get(twin.defaultEnvironmentId)!.resources = [];
  assert.throws(() => host.mainDirectory(twin.id));
  await assert.rejects(host.createIn(twin.id), /unavailable/);
});

test('a changing main during creation disposes the unpublished handle before attachment', async t => {
  const { ctx, state, env, other, owner } = await fixture(t);
  let disposed = false;
  const host = new WorkspaceHost(ctx, state, {
    create: async cwd => {
      env.resources = resources(other);
      return {
        agent: { id: 'new', session: { id: 'new', header: { id: 'new', cwd } } },
        dispose: async () => { disposed = true; },
      } as unknown as AgentHandle;
    },
  });
  await assert.rejects(host.createIn(owner.id), /changed/);
  assert.ok(disposed);
  assert.ok(!owner.sessionIds.includes('new'));
});

test('native workspace actions reject stale windows, scopes, panels and revisions and save only the reviewed draft', async t => {
  const { ctx, state, frames, window, dispatch, owner, twin, writes, main, other, next } = await fixture(t);
  await openWorkspace(ctx, state);
  assert.equal(frames[0]!.actual.id, owner.id);
  const paths = next.map(dir => dir.path);
  await dispatch('preview', 1, { paths }, { origin: { ...window, generation: 2, pane: 'main' } });
  await dispatch('read', 1, {}, { rowId: twin.id });
  await dispatch('preview', 1, { paths, scopeRevision: 1 });
  await dispatch('preview', 1, { paths }, { snapshotId: 0 });
  assert.equal(frames.length, 1);
  await dispatch('preview', 1, { paths });
  assert.equal(frames.at(-1)?.canSave, true);
  await dispatch('save', 1, { previewRevision: 1 });
  await dispatch('save', 2, { previewRevision: 0 });
  assert.equal(frames.at(-1)?.status, 'unavailable');
  assert.deepEqual(writes, []);
  await dispatch('preview', 3, { paths });
  await dispatch('save', 4, { previewRevision: 3, paths: [main, other] });
  await dispatch('save', 4, { previewRevision: 3 });
  assert.equal(frames.at(-1)?.status, 'saved');
  assert.deepEqual(writes, [{ id: 'env-one', table: resources(...paths) }]);
});

test('a concurrent edit replaces the comparison, cannot implicitly confirm itself and retains the draft', async t => {
  const { ctx, state, frames, dispatch, env, writes, main, other } = await fixture(t);
  await openWorkspace(ctx, state);
  await dispatch('preview', 1, { paths: [main, other] });
  env.resources = resources(other, main);
  await dispatch('save', 2, { previewRevision: 1 });
  const conflict = frames.at(-1)!;
  assert.equal(conflict.status, 'conflict');
  assert.equal(conflict.canSave, true);
  assert.equal(conflict.actual.directories[0]?.path, other);
  assert.deepEqual(writes, []);
  await dispatch('save', 3, { previewRevision: 2 });
  assert.deepEqual(writes, [{ id: 'env-one', table: resources(main, other) }]);
});

test('a frozen workspace acknowledges each owned request and still accepts close', async t => {
  const { ctx, state, dispatch, frames, writes, next } = await fixture(t);
  await openWorkspace(ctx, state);
  state.inputStopped = true;
  let revision = 0;
  for (const scope of ['read', 'stage', 'preview', 'save', 'create'] as const) {
    await dispatch(scope, ++revision, { paths: next.map(d => d.path) });
    assert.partialDeepStrictEqual(frames.at(-1), {
      scope, revision, scopeRevision: 0, status: scope === 'create' ? 'createFailed' : 'unavailable',
    });
  }
  await dispatch('close', ++revision);
  state.inputStopped = false;
  await dispatch('read', ++revision);
  assert.equal(frames.length, 6);
  assert.deepEqual(writes, []);
});

test('a missing workspace choice consumes its read scope without replacing the old selection or leaking the panel', async t => {
  const { ctx, state, dispatch, frames, owner } = await fixture(t);
  await openWorkspace(ctx, state);
  await dispatch('read', 1, { scopeRevision: 1 }, { rowId: 'gone' });
  assert.partialDeepStrictEqual(frames.at(-1), { scope: 'read', revision: 1, scopeRevision: 1, status: 'unavailable' });
  await dispatch('read', 2, { scopeRevision: 1 });
  assert.equal(frames.at(-1)?.actual.id, owner.id);
  await dispatch('close', 3, { scopeRevision: 1 });
  await dispatch('read', 4, { scopeRevision: 1 });
  assert.equal(frames.length, 3);
});

test('close targets the same snapshot even when Esc cancels an unsent scope change', async t => {
  const { ctx, state, frames, dispatch } = await fixture(t);
  await openWorkspace(ctx, state);
  await dispatch('close', 1, { scopeRevision: 1 }, { snapshotId: frames[0]!.snapshotId + 1 });
  await dispatch('read', 2);
  assert.equal(frames.length, 2);
  await dispatch('close', 4, { scopeRevision: 1 });
  await dispatch('read', 5);
  assert.equal(frames.length, 2);
});

test('late responses cannot replace a newer panel, restore a closed row or write after release', async t => {
  const { ctx, state, frames, dispatch, twin, main, other, writes } = await fixture(t);
  await Promise.all([openWorkspace(ctx, state), openWorkspace(ctx, state)]);
  assert.equal(frames.length, 1);
  const pending = dispatch('read', 1, { scopeRevision: 1 }, { rowId: twin.id });
  await dispatch('close', 2, { scopeRevision: 1 });
  await pending;
  assert.equal(frames.length, 1);
  frames.length = 0;
  await openWorkspace(ctx, state);
  await dispatch('preview', 1, { paths: [main, other] });
  const saving = dispatch('save', 2, { previewRevision: 1 });
  releaseWorkspace(state);
  await saving;
  assert.deepEqual(writes, []);
  assert.equal(frames.length, 2);
});
