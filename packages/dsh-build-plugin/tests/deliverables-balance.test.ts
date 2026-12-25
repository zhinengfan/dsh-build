import test from 'node:test';
import assert from 'node:assert/strict';
import { EventEmitter, on } from 'node:events';
import { setImmediate } from 'node:timers/promises';
import { Context } from '@deepseek-ai/cordis';
import type { ToolDefinition } from '@deepseek-ai/dsh-tools';
import type { SessionEvent } from '@deepseek-ai/dsh-session';
import { AccountBalance, type BalanceAccount } from '../src/runtime/account-balance.js';
import { installDeliverables, presentedFiles } from '../src/runtime/deliverables.js';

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

test('the official tool remains installed but new steps omit it while deliveries are off', async () => {
  const ctx = new Context();
  let registry!: Pick<Context['tools'], 'get' | 'getAll'>;
  const file = '/workspace/result.md';
  ctx.provide('agents', {
    list: () => [step.agent],
    turnBoundaryOf: () => ({ openTurnStartSeq: 4, lastTurn: 1 }),
  } as unknown as Context['agents']);
  ctx.provide('workingDirectory', {
    ensure: () => '/workspace',
  });
  ctx.provide('fs', {
    lstat: () => ({ type: 'file' }),
    resolve: () => file,
    stat: () => ({ type: 'file' }),
    processPath: (path: string) => path,
  });
  let enabled = true;
  const step = { agent: { session: { id: 'deliverables-test-session' } } };
  ctx.provide('tools', {
    get: () => undefined,
    include(source: typeof registry) { registry = source; },
  } as unknown as Context['tools']);
  try {
    let refresh: ReturnType<typeof installDeliverables>;
    await ctx.inject(['agents', 'tools'], scope => {
      refresh = installDeliverables(scope, (id) => id === step.agent.session.id && enabled);
    });
    const definition = registry.get('present', step.agent)!;
    assert.equal(definition.name, 'present');
    const exec = {
      agent: { session: {} }, signal: new AbortController().signal,
    } as Parameters<ToolDefinition['execute']>[1];
    assert.deepEqual(await definition.execute({ files: [{ path: 'result.md' }] }, exec), {
      turn: 1, files: [{ path: file }],
    });
    enabled = false;
    refresh!(step.agent as Parameters<NonNullable<typeof refresh>>[0]);
    assert.equal(registry.get('present', step.agent), undefined);
  } finally {
    await ctx.fiber.dispose();
  }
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
