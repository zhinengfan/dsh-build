import { test, type TestContext } from 'node:test';
import assert from 'node:assert/strict';
import { setImmediate } from 'node:timers/promises';
import type { Agent } from '@deepseek-ai/dsh-agent';
import { SessionId } from '@deepseek-ai/dsh-session';
import { SettingsConflictError, type SettingsNamespace, type SettingsPathOp } from '@deepseek-ai/dsh-settings';
import z from '@deepseek-ai/schemastery';
import { PresentationProjector } from '../src/projection.js';
import { WorkSurfaceBridge } from '../src/runtime/work-surfaces.js';
import { TeamMode } from '../src/runtime/team-mode.js';
import type { PresentationEvent, TuiAction } from '../src/types.js';

const ns = 'agent-team';
const window = { sessionId: 'root', generation: 4 };
type Action = Extract<TuiAction, { type: 'team-mode' }>;
type Snapshot = {
  enabled: boolean; available: boolean; saving: boolean; tasks: { id: string }[];
  mode: { revision: number; profile: string; access: string; target?: boolean; stage: string;
    defaultEnabled?: boolean; reason?: string; detail?: string };
};
const rejection = (code: string) => Object.assign(new Error('write refused by host'), { code });

async function fixture(t: TestContext, initial = false) {
  const events: PresentationEvent[] = [];
  const trace: string[] = [];
  const host = {
    enabled: initial, projection: true, owner: true, writable: true, offered: true, live: true,
    profile: 'isolated', service: true,
    beforeRoot: undefined as (() => void) | undefined,
    flush: undefined as (() => Promise<void>) | undefined,
    mutation: undefined as ((value: boolean) => Promise<void>) | undefined,
  };
  const row = {
    ns, revision: 4, value: { defaultEnabled: initial }, base: { defaultEnabled: false },
    user: (initial ? { defaultEnabled: true } : {}) as { defaultEnabled?: boolean },
    schema: z.object({ defaultEnabled: z.boolean().volatile() }).toJSON() as unknown,
  };
  const update = (value: boolean) => {
    row.revision++;
    row.value = { defaultEnabled: value };
    row.user = value ? { defaultEnabled: value } : {};
  };
  const settings = {
    get writable() { return host.writable; },
    describe(options: unknown) {
      assert.deepEqual(options, { redactSecrets: true });
      return host.offered ? [row] : [];
    },
    async mutate(entry: string, ops: SettingsPathOp[], revision: number) {
      const op = ops[0];
      assert.ok(op?.op === 'set' && typeof op.value === 'boolean');
      assert.equal(entry, ns);
      assert.deepEqual(ops, [{ op: 'set', path: ['defaultEnabled'], value: op.value }]);
      assert.equal(revision, row.revision);
      assert.equal(host.enabled, op.value, 'current tree must be active first');
      trace.push('default ' + op.value + ' @' + revision);
      if (host.mutation) return host.mutation(op.value);
      update(op.value);
    },
  };
  let notify: ((ns: string) => void) | undefined;
  const root = {
    session: { id: SessionId(window.sessionId) },
    ctx: {
      get: (key: string) => key === 'settings' && host.service ? settings
        : key === 'profileContext' ? { name: host.profile } : undefined,
      on: (key: string, listener: (ns: string) => void) => {
        if (key === 'settings/document-updated') notify = listener;
        return () => { if (notify === listener) notify = undefined; };
      },
    },
  } as unknown as Agent;
  const mode = new TeamMode(root.ctx);
  const start = async (generation: number) => {
    const bridge = new WorkSurfaceBridge({
      ...window, generation, agent: root, teamMode: mode,
      agents: { get: () => host.owner ? root : undefined },
      team: {
        setEnabled: async (agent, value) => {
          assert.equal(agent, root);
          trace.push('root ' + value);
          host.beforeRoot?.();
          host.enabled = value;
          await host.flush?.();
          trace.push('flushed');
        },
      },
      teamProjection: () => {
        trace.push('read ' + host.enabled);
        return host.projection ? {
          enabled: host.enabled,
          tasks: [{ id: 'kept', subject: 'test', description: '', status: 'pending',
            ready: true, blockedBy: [], writeScopeWarnings: [] }],
        } : undefined;
      },
      subagents: { rootOf: () => root, listDescendants: async () => [], interrupt() {} },
      projector: () => new PresentationProjector(), live: () => host.live, push: e => events.push(e),
    });
    t.after(() => bridge.dispose());
    await bridge.start();
    return bridge;
  };
  const bridge = await start(window.generation);
  const snapshot = () => (events.filter(e => e.kind === 'work_surface_snapshot').at(-1)!.payload as unknown as { team: Snapshot }).team;
  const apply = (scope: Action['scope'], revision = snapshot().mode.revision) =>
    bridge.memberAction({ ...window, type: 'team-mode', scope, revision });
  const writes = () => trace.filter(v => !v.startsWith('read'));
  return { bridge, start, host, row, settings, trace, update, snapshot, apply, writes,
    refresh: async () => { notify?.(ns); await setImmediate(); } };
}

test('opening, refreshing and stale controls never write. Each direction reads after flush and sends one versioned field', async t => {
  const h = await fixture(t);
  await h.bridge.refresh();
  const revision = h.snapshot().mode.revision;
  await h.apply('retry-default');
  await h.apply('confirm-default');
  await h.apply('enable', revision + 1);
  await h.bridge.memberAction({ ...window, type: 'team-mode', scope: 'enable', generation: 3, revision });
  assert.deepEqual(h.writes(), []);
  await h.apply('enable');
  assert.equal(h.snapshot().mode.stage, 'saved');
  const flushed = h.trace.indexOf('flushed');
  assert.ok(h.trace.slice(flushed + 1, h.trace.indexOf('default true @4')).includes('read true'));
  await h.apply('enable', revision);
  await h.apply('retry-default');
  await h.apply('disable');
  assert.deepEqual(h.writes(), ['root true', 'flushed', 'default true @4', 'root false', 'flushed', 'default false @5']);
  assert.equal(h.snapshot().enabled, false);
  assert.equal(h.snapshot().mode.defaultEnabled, false);
  assert.equal(h.snapshot().mode.stage, 'saved', 'the host can remove an override equal to its base');
  assert.equal(h.snapshot().tasks[0]!.id, 'kept');
});

test('an existing matching default needs no mutation, including the inherited base', async t => {
  for (const initial of [true, false]) {
    const h = await fixture(t, initial);
    h.update(!initial);
    await h.refresh();
    await h.apply(initial ? 'disable' : 'enable');
    assert.equal(h.snapshot().mode.stage, 'saved');
    assert.deepEqual(h.writes(), ['root ' + !initial, 'flushed']);
  }
});

test('a rejected root differs from an append followed by a failed flush or an unverifiable readback', async t => {
  const refused = await fixture(t);
  refused.host.beforeRoot = () => { throw new Error('before append'); };
  await refused.apply('enable');
  assert.equal(refused.snapshot().mode.stage, 'root-failed');
  assert.equal(refused.snapshot().enabled, false);
  const pending = await fixture(t);
  pending.host.flush = async () => { throw new Error('disk unavailable'); };
  await pending.apply('enable');
  assert.equal(pending.snapshot().enabled, true);
  assert.equal(pending.snapshot().mode.stage, 'unconfirmed');
  assert.match(pending.snapshot().mode.detail!, /disk unavailable/);
  const stale = await fixture(t);
  stale.host.flush = async () => { stale.host.enabled = false; };
  await stale.apply('enable');
  assert.equal(stale.snapshot().mode.stage, 'stale');
  for (const h of [refused, pending, stale]) {
    await h.apply('retry-default');
    assert.deepEqual(h.writes().filter(v => v !== 'flushed'), ['root true']);
  }
});

test('missing or protected rows, read-only profiles and missing services allow only the reviewed current tree', async t => {
  for (const kind of ['absent', 'field', 'secret', 'denied', 'service']) {
    const h = await fixture(t);
    if (kind === 'absent') h.host.offered = false;
    if (kind === 'field') h.row.schema = z.object({ another: z.boolean() }).toJSON();
    if (kind === 'secret') h.row.schema = z.object({ defaultEnabled: z.boolean().role('secret') }).toJSON();
    if (kind === 'denied') h.host.writable = false;
    if (kind === 'service') h.host.service = false;
    await h.refresh();
    assert.equal(h.snapshot().mode.access, kind === 'denied' ? 'denied' : 'missing');
    assert.equal(h.snapshot().mode.profile, 'isolated');
    if (kind === 'secret' || kind === 'field') assert.match(h.snapshot().mode.reason!, /defaultEnabled/);
    await h.apply('enable');
    assert.equal(h.snapshot().mode.stage, 'current-only');
    await h.apply('retry-default');
    await h.apply('disable');
    assert.deepEqual(h.writes(), ['root true', 'flushed', 'root false', 'flushed']);
  }
});

test('a write-time refusal disables retry and later default operations on the same descriptor', async t => {
  for (const error of [rejection('EROFS'), rejection('EACCES'), new Error('Config field "defaultEnabled" is not volatile'),
    new Error('No configurable plugin entry "agent-team"')]) {
    const h = await fixture(t);
    h.host.mutation = async () => { throw error; };
    await h.apply('enable');
    assert.equal(h.snapshot().mode.access, error.message.startsWith('No ') ? 'missing' : 'denied');
    assert.ok(h.snapshot().mode.reason?.includes(error.message));
    assert.equal(h.snapshot().mode.stage, 'current-only');
    await h.apply('retry-default');
    await h.apply('disable');
    await h.apply('enable');
    assert.deepEqual(h.writes(), ['root true', 'flushed', 'default true @4', 'root false', 'flushed', 'root true', 'flushed']);
  }
});

test('only a confirmed failed default retries once with the original choice, in both directions', async t => {
  for (const initial of [true, false]) {
    const h = await fixture(t, initial);
    h.host.mutation = async () => { throw rejection('ENOSPC'); };
    await h.apply(initial ? 'disable' : 'enable');
    assert.equal(h.snapshot().mode.stage, 'failed');
    assert.equal(h.snapshot().mode.target, !initial);
    const revision = h.snapshot().mode.revision;
    await h.apply('confirm-default');
    h.host.mutation = undefined;
    await Promise.all([h.apply('retry-default', revision), h.apply('retry-default', revision)]);
    await h.apply('retry-default');
    assert.deepEqual(h.writes(), ['root ' + !initial, 'flushed', 'default ' + !initial + ' @4', 'default ' + !initial + ' @4']);
    assert.equal(h.snapshot().mode.stage, 'saved');
    assert.equal(h.snapshot().enabled, !initial);
  }
});

test('another change to the current tree permanently retires a previously valid default retry', async t => {
  const h = await fixture(t);
  h.host.mutation = async () => { throw rejection('EIO'); };
  await h.apply('enable');
  const failed = h.snapshot().mode;
  assert.equal(failed.stage, 'failed');
  h.host.enabled = false;
  await h.bridge.refresh();
  assert.equal(h.snapshot().mode.stage, 'stale');
  h.host.enabled = true;
  await h.bridge.refresh();
  assert.equal(h.snapshot().mode.stage, 'stale');
  assert.ok(h.snapshot().mode.revision > failed.revision);
  await h.apply('retry-default', failed.revision);
  await h.apply('retry-default');
  assert.deepEqual(h.writes(), ['root true', 'flushed', 'default true @4']);
});

test('a conflict preserves the selection and needs a new explicit confirmation at the fresh revision', async t => {
  const h = await fixture(t);
  h.host.mutation = async () => {
    h.update(false);
    throw new SettingsConflictError(ns as SettingsNamespace, 4, 5);
  };
  const original = h.snapshot().mode.revision;
  await h.apply('enable');
  assert.equal(h.snapshot().mode.stage, 'conflict');
  assert.equal(h.snapshot().mode.defaultEnabled, false);
  assert.equal(h.snapshot().mode.target, true);
  await h.apply('retry-default');
  await h.apply('confirm-default', original);
  assert.deepEqual(h.writes(), ['root true', 'flushed', 'default true @4']);
  h.host.mutation = undefined;
  await h.apply('confirm-default');
  assert.deepEqual(h.writes(), ['root true', 'flushed', 'default true @4', 'default true @5']);
  assert.equal(h.snapshot().mode.stage, 'saved');
});

test('settings changes before confirmation, during the flush, or before retry never silently replace a revision', async t => {
  for (const timing of ['before', 'during', 'retry']) {
    const h = await fixture(t);
    if (timing === 'before') h.update(false);
    if (timing === 'during') h.host.flush = async () => h.update(false);
    if (timing === 'retry') h.host.mutation = async () => { throw rejection('EIO'); };
    await h.apply('enable');
    if (timing === 'retry') {
      h.update(false);
      h.host.mutation = undefined;
      await h.apply('retry-default');
    }
    assert.equal(h.snapshot().mode.stage, timing === 'before' ? 'changed' : 'conflict');
    assert.equal(h.snapshot().mode.target, true);
    if (timing === 'before') assert.deepEqual(h.writes(), []);
    await h.apply(timing === 'before' ? 'enable' : 'confirm-default');
    assert.equal(h.snapshot().mode.stage, 'saved');
    assert.equal(h.writes().filter(v => v.startsWith('root')).length, 1);
    assert.equal(h.writes().at(-1), 'default true @5');
  }
});

test('lost replies, unverifiable readbacks and ineffective edits never advertise retry', async t => {
  for (const kind of ['lost', 'timeout', 'gone', 'mismatch', 'ineffective', 'changed']) {
    const h = await fixture(t);
    h.host.mutation = async value => {
      if (kind === 'lost') { h.update(value); throw new Error('lost reply'); }
      if (kind === 'timeout') throw rejection('ETIMEDOUT');
      if (kind === 'gone') { h.host.offered = false; throw rejection('EIO'); }
      if (kind === 'ineffective') { h.update(value); h.row.value.defaultEnabled = false; }
      if (kind === 'changed') { h.update(false); throw rejection('EIO'); }
    };
    await h.apply('enable');
    assert.equal(h.snapshot().mode.stage, kind === 'ineffective' ? 'overridden' : 'unknown', kind);
    await h.apply('retry-default');
    assert.deepEqual(h.writes(), ['root true', 'flushed', 'default true @4']);
  }
});

test('duplicate keys and a rebind during root flush cannot issue another write or cross to the second step', async t => {
  const h = await fixture(t);
  let release!: () => void;
  const gate = new Promise<void>(resolve => { release = resolve; });
  h.host.flush = () => gate;
  const first = h.apply('enable');
  assert.equal(h.snapshot().saving, true);
  await h.apply('disable');
  h.bridge.dispose();
  const rebound = await h.start(5);
  await rebound.memberAction({ ...window, generation: 5, type: 'team-mode', scope: 'disable', revision: h.snapshot().mode.revision });
  release();
  await first;
  assert.deepEqual(h.writes(), ['root true', 'flushed']);
  assert.equal(h.snapshot().mode.stage, 'stale');
  assert.equal(h.snapshot().saving, false);
});
