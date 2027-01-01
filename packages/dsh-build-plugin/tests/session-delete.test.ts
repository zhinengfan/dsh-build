import assert from 'node:assert/strict';
import { mkdtemp, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test, type TestContext } from 'node:test';
import { Context, type Logger } from '@deepseek-ai/cordis';
import { SessionId } from '@deepseek-ai/dsh-session';
import {
  WorkspaceSessionDeleteFailedError,
  WorkspaceSessionDeleteOriginError,
  WorkspaceSessionDeleteUnsupportedError,
  WorkspaceSessionReleaseTimeoutError,
} from '@deepseek-ai/dsh-workspace';
import { setUiLocale } from '../src/i18n.js';
import { buildResumePickerControlEvent, buildResumePickerRefreshEvent, liveResumeSnapshot, releaseResumeSnapshot } from '../src/runtime/resume-picker-runtime.js';
import { SessionCatalog } from '../src/runtime/session-catalog.js';
import { runSessionDelete } from '../src/runtime/session-delete.js';
import { bindSessionRelease } from '../src/runtime/session-release.js';
import type { RuntimeState } from '../src/runtime/state.js';
import type { ExitDrafts, PresentationEvent, TuiAction } from '../src/types.js';
import { pickerObservation, pickerProjections } from './helpers/resume-picker.js';

setUiLocale('zh');
const root = SessionId('session-12345678-1111-2222-3333-444444444444');
const twin = SessionId('session-12345678-1111-2222-3333-555555555555');
const related = SessionId('related');
const fork = SessionId('ordinary-fork');
type Action = Extract<TuiAction, { type: 'resume-delete' }>;

async function fixture(t: TestContext) {
  const dir = await mkdtemp(join(tmpdir(), 'dsh-build-delete-'));
  const ctx = new Context();
  const logger = { info() {}, warn() {}, error() {} } as unknown as Logger;
  const events: PresentationEvent[] = [];
  const state = {
    disposed: false, tuiReady: true, deliveredWindow: null, activeSessionId: null,
    sessionCatalog: new SessionCatalog({ cacheFile: join(dir, 'catalog.json') }),
    native: { pushEvents: (batch: PresentationEvent[]) => events.push(...batch) },
  } as unknown as RuntimeState;
  const storage = {
    ids: [root, twin, related, fork],
    supported: true, offline: false, hiddenChild: false,
    capabilities: () => ({ delete: storage.supported }),
    async list() {
      if (storage.offline) throw new Error('inventory unavailable');
      return storage.ids.map(id => ({ header: {
        id, createdAt: 1,
        ...(id === fork ? { parentSession: root } : {}),
        ...(storage.hiddenChild && id === related ? { origin: 'subagent', parentSession: root } : {}),
      } }));
    },
  };
  const calls: string[][] = [];
  const registry = {
    pinnedSessionIds: [] as string[], archivedSessionIds: [] as string[],
    async result(): Promise<unknown> { return [root, related]; },
    async deleteSession(...args: string[]) { calls.push(args); return registry.result(); },
    async delete() { assert.fail('workspace registration must be preserved'); },
    async archiveSession() { assert.fail('archive is a separate action'); },
  };
  ctx.provide('sessionPersistence', storage);
  ctx.provide('workspaceRegistry', registry);
  ctx.provide('sessionQuery', { observeSession: async () => pickerObservation([{ type: 'session/title', data: { title: 'same' } }], false) });
  ctx.provide('sessionProjections', pickerProjections);
  ctx.provide('sessionSearch', { backend: 'sqlite', capabilities() { assert.fail('index capabilities are unrelated'); } });
  bindSessionRelease(ctx, state, logger);
  t.after(async () => {
    state.disposed = true;
    releaseResumeSnapshot(state);
    await ctx.fiber.dispose();
    await rm(dir, { recursive: true, force: true });
  });
  await buildResumePickerControlEvent(ctx, state);
  const life = liveResumeSnapshot(state)!;
  const initial = { snapshotId: life.snapshotId, revision: life.revision };
  const send = (action: Action) => runSessionDelete(ctx, state, logger, action);
  const action = (scope: Action['scope'], values?: ExitDrafts, sessionId: string = root, requestId = 'request') => {
    const common = { type: 'resume-delete' as const, sessionId, requestId, values };
    return send(scope === 'prepare' ? { ...common, scope, ...initial } : { ...common, scope });
  };
  const response = () => {
    const data = events.filter(e => e.kind === 'resume_delete').at(-1)?.payload;
    assert.ok(data && typeof data === 'object' && !Array.isArray(data));
    assert.equal(data.sessionId, root);
    assert.ok(typeof data.message === 'string');
    return { status: data.status, message: data.message };
  };
  const ids = () => liveResumeSnapshot(state)?.lastRows.map(row => row.sessionId).sort();
  const gone = (...sessionIds: SessionId[]) => ctx.parallel('workspace/session-deleted', { sessionIds });
  return { storage, registry, calls, action, response, ids, life, ctx, state, gone, events };
}

test('SQLite session persistence refuses before confirmation. A SQLite search index does not block JSONL', async t => {
  const h = await fixture(t);
  h.storage.supported = false;
  await h.action('prepare');
  assert.equal(h.response().status, 'unsupported');
  assert.match(h.response().message, /SQLite.*搜索索引/);
  await h.action('confirm');
  h.storage.supported = true;
  await h.action('prepare', undefined, root, 'second');
  assert.equal(h.response().status, 'ready');
  h.storage.supported = false;
  await h.action('confirm', undefined, root, 'second');
  assert.equal(h.response().status, 'unsupported');
  assert.deepEqual(h.calls, []);
});

test('cancel, expired opens, arbitrary IDs and unprepared confirmations make zero registry writes', async t => {
  const h = await fixture(t);
  await h.action('confirm');
  await h.action('prepare');
  await h.action('cancel');
  await h.action('confirm');
  await h.action('prepare', undefined, 'unknown', 'other');
  await h.action('confirm', undefined, 'unknown', 'other');
  await h.action('prepare', undefined, root, 'last');
  await buildResumePickerControlEvent(h.ctx, h.state);
  await h.action('confirm', undefined, root, 'last');
  assert.equal(h.response().status, 'failed');
  assert.deepEqual(h.calls, []);
});

test('a failed capability read does not offer confirmation or infer support from the index', async t => {
  const h = await fixture(t);
  h.storage.capabilities = () => { throw new Error('session storage unavailable'); };
  await h.action('prepare');
  assert.equal(h.response().status, 'failed');
  assert.match(h.response().message, /session storage unavailable/);
  await h.action('confirm');
  assert.deepEqual(h.calls, []);
});

test('a same-title reorder and duplicate delivery submit the full frozen ID once. Only returned IDs leave the list', async t => {
  const h = await fixture(t);
  assert.equal(h.life.lastRows.filter(row => row.title === 'same').length, 4);
  await h.action('prepare');
  h.life.lastRows.reverse();
  await h.action('confirm', undefined, twin);
  await h.action('confirm', undefined, root, 'other');
  assert.equal(h.calls.length, 0);
  const first = h.action('confirm');
  await h.action('confirm');
  await first;
  assert.equal(h.response().status, 'success');
  assert.match(h.response().message, /2 条/);
  assert.deepEqual(h.ids(), [fork, twin].sort());
  await buildResumePickerRefreshEvent(h.ctx, h.state);
  assert.deepEqual(h.ids(), [fork, twin].sort(), 'a stale listing cannot resurrect acknowledged IDs');
  await h.action('confirm');
  assert.deepEqual(h.calls, [[root]]);
});

test('delete warns only for the selected live subagent tree and rechecks it on confirmation', async t => {
  const h = await fixture(t);
  const child = (id: string, parentSession: string, origin = 'subagent') => ({
    id, status: 'running', session: { header: { id, origin, parentSession } },
  });
  const agents = [child('sibling', twin), child('fork', root, 'fork')];
  h.ctx.provide('agents', { list: () => agents });
  h.ctx.provide('subagents', { rootOf: (agent: { id: string }) => ({ id: agent.id === 'sibling' ? twin : root }) });
  await h.action('prepare');
  assert.doesNotMatch(h.response().message, /进行中的回合|无法核实/);
  agents.push(child('nested', 'non-resident'));
  await h.action('confirm');
  assert.match(h.response().message, /已变化/);
  await h.action('prepare', undefined, root, 'nested');
  assert.match(h.response().message, /进行中的回合/);
  agents.push(child('direct', root));
  await h.action('confirm', undefined, root, 'nested');
  assert.match(h.response().message, /已变化/);
  assert.deepEqual(h.calls, []);
});

test('delete warns when the live agent list cannot be read', async t => {
  const h = await fixture(t);
  h.ctx.provide('agents', { list() { throw new Error('offline'); } });
  await h.action('prepare');
  assert.match(h.response().message, /无法核实待处理内容/);
  assert.deepEqual(h.calls, []);
});

test('pending local edits are visible and must match the confirmed draft revision', async t => {
  const h = await fixture(t);
  const local = { draftRoots: [root], draftSessions: [related], draftSignature: 'first' };
  await h.action('prepare', local);
  assert.match(h.response().message, /未交内容.*草稿/);
  await h.action('confirm', { ...local, draftSignature: 'changed' });
  assert.match(h.response().message, /已变化/);
  assert.deepEqual(h.calls, []);
  await h.action('prepare', local, root, 'next');
  await h.action('confirm', local, root, 'next');
  assert.deepEqual(h.calls, [[root]]);
});

for (const [label, error, status, pattern] of [
  ['creator still present', new WorkspaceSessionDeleteOriginError(root), 'failed', /创建者仍在/],
  ['unsupported at commit', new WorkspaceSessionDeleteUnsupportedError(root), 'unsupported', /does not support deletion/],
  ['explicit failure', new Error('writer lock held'), 'failed', /writer lock held/],
  ['host release timeout', new WorkspaceSessionReleaseTimeoutError(root, [root, related], 913), 'timeout', /停止和释放可能仍在进行.*\n.*913 ms/],
  ['lost connection', Object.assign(new Error('socket interrupted'), { code: 'ECONNRESET' }), 'unknown', /结果未知/],
] as const) {
  test(label + ' is reported without automatic replay', async t => {
    const h = await fixture(t);
    h.registry.result = async () => { throw error; };
    await h.action('prepare');
    await h.action('confirm');
    assert.equal(h.response().status, status);
    assert.match(h.response().message, pattern);
    await h.action('refresh');
    await h.action('confirm');
    assert.deepEqual(h.calls, [[root]]);
    assert.equal(h.ids()?.length, 4);
  });
}

test('deletion hides failure details and strips terminal controls from displayed IDs', async t => {
  const h = await fixture(t);
  h.registry.result = async () => {
    throw Object.assign(new Error('partial'), {
      cause: new Error('private cause\nAuthorization: Digest <sample>'),
      remainingSessionIds: ['related\x1b[31m-id\u202e'],
    });
  };
  await h.action('prepare');
  await h.action('confirm');
  const { status, message } = h.response();
  assert.equal(status, 'partial');
  assert.match(message, /已隐藏/);
  assert.match(message, /related-id/);
  assert.doesNotMatch(message, /private cause|sample|\x1b|\u202e/);
  assert.deepEqual(h.calls, [[root]]);
});

test('stop alone retains the list. Only exact deletion notifications remove rows', async t => {
  const h = await fixture(t);
  await h.ctx.parallel('workspace/session-stop', { sessionIds: [root, related] });
  assert.equal(h.ids()?.length, 4);
  await h.action('prepare');
  await h.gone(root);
  await h.action('confirm');
  assert.deepEqual(h.calls, []);
  assert.deepEqual(h.ids(), [fork, twin, related].sort());
  assert.match(h.response().message, /已收到删除通知/);
});

test('release timeout retains RC2 and wrapped IDs for notifications and refresh without retrying deletion', async t => {
  const h = await fixture(t);
  const timeout = Object.assign(new WorkspaceSessionReleaseTimeoutError(root, [root, related], 913), {
    remainingSessionIds: [root, fork],
  });
  h.registry.result = async () => {
    await h.gone(related);
    throw timeout;
  };
  await h.action('prepare');
  await h.action('confirm');
  assert.equal(h.response().status, 'timeout');
  assert.match(h.response().message, /已收到删除通知.*related/);
  assert.ok(h.response().message.includes(fork));
  h.storage.ids = [root, twin];
  await h.action('refresh');
  assert.match(h.response().message, /刷新时仍在.*session-123/);
  assert.ok(h.response().message.includes('刷新时未找到') && h.response().message.includes(fork));
  assert.equal(h.response().status, 'timeout');
  assert.deepEqual(h.calls, [[root]]);
});

test('an empty remaining set is not proof of partial deletion', async t => {
  const h = await fixture(t);
  h.registry.result = async () => { throw new WorkspaceSessionDeleteFailedError(root, [], new Error('busy')); };
  await h.action('prepare');
  await h.action('confirm');
  assert.equal(h.response().status, 'failed');
});

test('whole-set remainingSessionIds are provisional. Notifications, failed reads and complete inventories stay distinct', async t => {
  const h = await fixture(t);
  h.registry.result = async () => {
    await h.gone(related);
    throw new WorkspaceSessionDeleteFailedError(root, [root, related], new Error('registry write failed'));
  };
  await h.action('prepare');
  await h.action('confirm');
  assert.equal(h.response().status, 'partial');
  assert.match(h.response().message, /registry write failed/);
  assert.doesNotMatch(h.response().message, /still exist/);
  assert.match(h.response().message, /状态未知.*session-123/);
  assert.match(h.response().message, /已收到删除通知.*related/);
  h.storage.offline = true;
  await h.action('refresh');
  assert.match(h.response().message, /状态未知/);
  assert.deepEqual(h.ids(), [root, twin, fork].sort());
  h.storage.offline = false;
  h.storage.ids = [twin, fork];
  await h.action('refresh');
  assert.match(h.response().message, /刷新时未找到.*session-123/);
  assert.deepEqual(h.ids(), [twin, fork].sort());
  await h.gone(root);
  assert.match(h.response().message, /已收到删除通知.*session-123/);
  assert.deepEqual(h.calls, [[root]]);
});

test('refresh verifies host-reported IDs against the whole inventory, even when the picker hides a subagent', async t => {
  const h = await fixture(t);
  h.storage.hiddenChild = true;
  await buildResumePickerRefreshEvent(h.ctx, h.state);
  assert.ok(!h.ids()?.includes(related));
  h.registry.result = async () => { throw new WorkspaceSessionDeleteFailedError(root, [root, related], new Error('busy')); };
  await h.action('prepare');
  await h.action('confirm');
  await h.action('refresh');
  assert.match(h.response().message, /刷新时仍在.*related/);
  assert.deepEqual(h.calls, [[root]]);
});

test('lost, empty or misaddressed results remain unknown. Refresh only reports the observed state', async t => {
  const h = await fixture(t);
  for (const [i, answer] of [undefined, [], [twin], [root, 32], [root, root]].entries()) {
    h.registry.result = async () => answer;
    await h.action('prepare', undefined, root, String(i));
    await h.action('confirm', undefined, root, String(i));
    assert.equal(h.response().status, 'unknown');
    await h.action('refresh', undefined, root, String(i));
    assert.match(h.response().message, /刷新时仍在/);
    assert.equal(h.response().status, 'unknown');
    assert.equal(h.calls.length, i + 1);
    assert.equal(h.ids()?.length, 4);
  }
});

test('a failed check clears stale presence and only exact notices resolve the affected ID', async t => {
  const h = await fixture(t);
  h.registry.result = async () => undefined;
  await h.action('prepare');
  await h.action('confirm');
  await h.action('refresh');
  assert.match(h.response().message, /刷新时仍在/);
  h.storage.offline = true;
  await h.action('refresh');
  assert.match(h.response().message, /待核对，状态未知/);
  assert.doesNotMatch(h.response().message, /仍在|未找到/);
  await h.gone(twin);
  assert.doesNotMatch(h.response().message, /已收到删除/);
  await h.gone(root);
  assert.match(h.response().message, /已收到删除通知/);
  assert.deepEqual(h.ids(), [fork, related].sort());
  assert.deepEqual(h.calls, [[root]]);
});

test('refresh after a lost confirmation retires it without ever submitting the delete', async t => {
  const h = await fixture(t);
  await h.action('prepare');
  const reading = h.action('refresh');
  await h.action('confirm');
  await reading;
  assert.equal(h.response().status, 'unknown');
  assert.match(h.response().message, /刷新时仍在/);
  await h.action('confirm');
  assert.deepEqual(h.calls, []);
});

test('an unsettled delete can be checked without a client deadline and the eventual result still wins', async t => {
  const h = await fixture(t);
  let finish!: () => void;
  h.registry.result = () => new Promise(resolve => { finish = () => resolve([root]); });
  await h.action('prepare');
  const deleting = h.action('confirm');
  await h.action('refresh');
  assert.equal(h.response().status, 'waiting');
  assert.match(h.response().message, /结果未知/);
  await h.action('confirm');
  finish();
  await deleting;
  assert.equal(h.response().status, 'success');
  assert.deepEqual(h.calls, [[root]]);
});
