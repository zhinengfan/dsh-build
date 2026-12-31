import test from 'node:test';
import assert from 'node:assert/strict';
import { EventEmitter, on } from 'node:events';
import { setImmediate } from 'node:timers/promises';
import type { Context } from '@deepseek-ai/cordis';
import type { PluginConfig } from '../src/types.js';
import type { SessionEvent } from '@deepseek-ai/dsh-session';
import { AccountBalance, type BalanceAccount } from '../src/runtime/account-balance.js';
import { bindPresentSetting, presentedFiles } from '../src/runtime/deliverables.js';

type Update = Awaited<ReturnType<BalanceAccount['watch']> extends AsyncIterable<infer Event> ? Event : never>;
type Balance = Awaited<ReturnType<BalanceAccount['getBalance']>>;

test('a new account invalidates a pending balance and a failed refresh labels its last amount', async () => {
  const emitter = new EventEmitter();
  const reads: Array<(result: Balance) => void> = [];
  const service: BalanceAccount = {
    async *watch(signal) {
      for await (const [event] of on(emitter, 'update', { signal })) yield event as Update;
    },
    getBalance: () => new Promise(resolve => { reads.push(resolve); }),
  };
  const balance = new AccountBalance(service, () => {});
  const state = (type: Update['type'], status: Update['state']['status']) => {
    emitter.emit('update', { type, state: { status } } satisfies Update);
  };
  const wallet = (amount: string) => ({
    status: 'ready', value: [{ currency: 'CNY', balance: amount }], bonusWallets: [],
  } as const);
  try {
    state('snapshot', 'credential-stored');
    await setImmediate();
    balance.refresh();
    balance.refresh();
    await setImmediate();
    assert.equal(reads.length, 1);

    state('credentials-changed', 'credential-stored');
    await setImmediate();
    assert.equal(reads.length, 2);
    reads[0]!(wallet('35.00'));
    reads[1]!(wallet('9.00'));
    await setImmediate();
    assert.equal(balance.display('en').deepseekBalance, 'Balance CNY 9.00');
    assert.equal(balance.display('en').deepseekBalanceState, 'available');

    balance.refresh(true);
    await setImmediate();
    reads[2]!({ status: 'failed' });
    await setImmediate();
    assert.equal(balance.display('en').deepseekBalance, 'Balance CNY 9.00 (last)');
    assert.equal(balance.display('en').deepseekBalanceState, 'stale');

    state('credentials-changed', 'signed-out');
    await setImmediate();
    assert.deepEqual(balance.display('en'), { deepseekBalanceState: 'signed-out', deepseekBalanceDetail: ['Sign in with /login'] });
  } finally {
    balance.dispose();
  }
});

test('the user setting can only restrict the preset executor, including agents created while disabled', () => {
  const events = new EventEmitter();
  const restricted = new Set<string>();
  const agent = (id: string) => ({
    ctx: { tools: {
      restrict(filter: { deny: string[] }) {
        assert.deepEqual(filter, { deny: ['present'] });
        assert.ok(!restricted.has(id));
        restricted.add(id);
        return () => restricted.delete(id);
      },
    } },
  });
  const agents = [agent('native')];
  let enabled = false;
  let dispose: () => void = () => assert.fail('no disposer');
  const ctx = {
    on: events.on.bind(events),
    agents: { list: () => agents },
    effect: (setup: () => () => void) => { dispose = setup(); },
  } as unknown as Context;
  bindPresentSetting(ctx, { presentEnabled: { get: () => enabled } } as PluginConfig);
  const child = agent('ptc');
  agents.push(child);
  events.emit('agent/created', { agent: child });
  assert.deepEqual([...restricted], ['native', 'ptc']);
  enabled = true;
  events.emit('settings/document-updated', 'other', 1);
  assert.equal(restricted.size, 2);
  events.emit('settings/document-updated', 'dsh-build', 2);
  assert.equal(restricted.size, 0);
  enabled = false;
  events.emit('settings/document-updated', 'dsh-build', 3);
  events.emit('settings/document-updated', 'dsh-build', 4);
  assert.deepEqual([...restricted], ['native', 'ptc']);
  events.emit('agent/disposed', { agent: child });
  assert.deepEqual([...restricted], ['native']);
  dispose();
  assert.equal(restricted.size, 0);
});

test('file delivery from one turn uses the latest description of each exact path', () => {
  const report = '/tmp/review report.md';
  const records = [
    { turn: 1, files: [{ path: report, description: 'First description' }] },
    { turn: 1, files: [{ path: report, description: 'Final description' }, { path: '/tmp/log.txt' }] },
    { turn: 2, files: [{ path: '/tmp/later.txt' }] },
  ].map((data) => ({ type: 'deliverables/presented', data })) as unknown as SessionEvent[];
  assert.deepEqual(presentedFiles(records, 1), [
    { path: report, description: 'Final description' },
    { path: '/tmp/log.txt' },
  ]);
});
