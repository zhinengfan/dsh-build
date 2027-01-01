import assert from 'node:assert/strict';
import test from 'node:test';
import { Context, type Logger } from '@deepseek-ai/cordis';
import type { UserMessage } from '@deepseek-ai/dsh-llm';
import { testSession } from './helpers/session.js';
import { appendPluginRecord } from '@deepseek-ai/dsh-session-store';
import { hasShellRecord, pendingShellCheckpoint, shellDeliveries } from '../src/runtime/shell-exit.js';
import type { Agent } from '@deepseek-ai/dsh-agent';
import type { ShellExecRequest, ShellExecSpec, ShellRunResult } from '@deepseek-ai/dsh-shell';
import {
  abortInlineShellForSession,
  repushInlineShells,
  runInlineShell,
  stopInlineShells,
} from '../src/runtime/inline-shell.js';
import type { RuntimeState } from '../src/runtime/state.js';
import { validateShellEvent } from '../src/shell.js';
import type { PresentationEvent } from '../src/types.js';

function deferred<T>() {
  let fulfill: ((value: T) => void) | undefined;
  const promise = new Promise<T>((resolve) => { fulfill = resolve; });
  return { promise, resolve: (value: T) => fulfill?.(value) };
}

const success: ShellRunResult = {
  exitCode: 0,
  signal: null,
  timedOut: false,
  aborted: false,
  timeoutMs: 5000,
  stdout: { text: 'hello world\n', truncated: false },
  stderr: { text: '', truncated: false },
  sandbox: { mode: 'read-only', denied: false },
};
const policy = { mode: 'read-only', workspaceRoot: '/tmp/work' } as const;
const dshEnv = { DSH_SHELL: '1' };

function makeHarness() {
  const pushed: PresentationEvent[] = [];
  const injected: UserMessage[] = [];
  const warnings: string[] = [];
  const specs: ShellExecSpec[] = [];
  const state = {
    disposed: false,
    inputStopped: false,
    tuiReady: true,
    native: { pushEvents: (events: PresentationEvent[]) => pushed.push(...events) },
  } as unknown as RuntimeState;
  const logger = { warn: (message: string) => warnings.push(message) } as unknown as Logger;
  const makeAgent = (id: string) => ({
    id,
    session: { id, header: { cwd: '/tmp/original' } },
    inject: (message: UserMessage) => injected.push(message),
  }) as unknown as Agent;
  const agent = makeAgent('session-a');
  const services = {
    shell: {
      sandboxMode: 'workspace-write' as string | undefined,
      resolve(request: ShellExecRequest): ShellExecSpec {
        assert.equal(request.sandboxPolicy, policy);
        assert.equal(request.dshEnv, dshEnv);
        assert.equal(request.workdir, '/tmp/work');
        return { ...request, workdir: request.workdir, timeoutMs: 5000, onExpiry: 'kill',
          stdoutMaxBytes: 1024, sandboxPolicy: request.sandboxPolicy };
      },
      async execute(spec: ShellExecSpec) {
        specs.push(spec);
        return { result: async () => success };
      },
    },
    workingDirectory: {
      async ensure(_agent: Agent, signal: AbortSignal) {
        assert.ok(signal);
        return '/tmp/work';
      },
    },
    sandboxPolicy: { resolve: (_input: { session: Agent['session'] }) => policy },
    shellEnv: { collect: (_input: { agent: Agent; signal: AbortSignal }) => dshEnv },
  };
  const ctx = { get: (name: keyof typeof services) => services[name] } as unknown as Context;
  const run = (submissionId: string, owner = agent) => runInlineShell(ctx, state, logger, owner, {
    type: 'shell-execute', submissionId, command: 'printf hello', sessionId: String(owner.id),
  });
  function records() {
    return pushed.flatMap((event) => {
      if (event.kind !== 'dsh-build/shell') return [];
      const record = validateShellEvent(event.payload);
      assert.ok(record);
      return [{ ...record, sessionId: event.sessionId }];
    });
  }
  return { pushed, injected, warnings, specs, state, agent, makeAgent, services, run, records };
}

test('rejects a missing shell service with a receipt and no carrier', async () => {
  const h = makeHarness();
  Reflect.deleteProperty(h.services, 'shell');
  await h.run('missing-shell');
  assert.deepEqual(h.pushed.map((event) => event.kind), ['shell-submit-rejected']);
  assert.deepEqual(h.injected, []);
});

test('passes the session policy, environment and validated directory to the host executor', async () => {
  const h = makeHarness();
  h.services.sandboxPolicy.resolve = ({ session }) => {
    assert.equal(session, h.agent.session);
    return policy;
  };
  h.services.shellEnv.collect = ({ agent, signal }) => {
    assert.equal(agent, h.agent);
    assert.ok(signal);
    return dshEnv;
  };
  await h.run('successful');
  assert.equal(h.specs.length, 1);
  assert.deepEqual(h.pushed.map((event) => event.kind), [
    'dsh-build/shell', 'shell-submit-accepted', 'dsh-build/shell', 'dsh-build/shell',
  ]);
  assert.deepEqual(h.records().map((record) => record.state), ['running', 'running', 'success']);
  const settled = h.records().at(-1)!;
  assert.equal(settled.stdout, success.stdout.text);
  assert.equal(settled.cwd, '/tmp/work');
  assert.equal(settled.exitCode, 0);
  assert.equal(h.injected.length, 1);
  const message = h.injected[0]!;
  const { sessionId, ...record } = settled;
  assert.equal(sessionId, 'session-a');
  assert.equal(message.source.kind, 'dsh-build');
  assert.ok('meta' in message);
  assert.deepEqual(message.meta, { 'dsh-build/shell': record });
});

for (const [service, method] of [
  ['workingDirectory', 'ensure'], ['sandboxPolicy', 'resolve'], ['shellEnv', 'collect'],
] as const) {
  test(`fails closed when ${service} rejects host preparation`, async () => {
    const h = makeHarness();
    h.services.shell.resolve = () => assert.fail('no shell resolve on preparation failure');
    const reason = `fixture rejected ${service}`;
    Reflect.set(h.services[service], method, () => { throw new Error(reason); });
    await h.run('prep-failure');
    assert.deepEqual(h.specs, []);
    assert.deepEqual(h.injected, []);
    assert.deepEqual(h.pushed.map((event) => event.kind), [
      'dsh-build/shell', 'dsh-build/shell', 'shell-submit-rejected',
    ]);
    assert.deepEqual(h.pushed.at(-1)?.payload, { submissionId: 'prep-failure', reason });
    assert.equal(h.records().at(-1)?.state, 'dropped');
  });
}

test('does not start an executor without sandbox support under a restricted session policy', async () => {
  const h = makeHarness();
  h.services.shell.sandboxMode = undefined;
  await h.run('unconfined-shell');
  assert.deepEqual(h.specs, []);
  assert.deepEqual(h.injected, []);
  assert.equal(h.pushed.at(-1)?.kind, 'shell-submit-rejected');
});

test('tracks concurrent runs by execution and only cancels the requested session', async () => {
  const h = makeHarness();
  const other = h.makeAgent('session-b');
  const running = deferred<void>();
  const first = deferred<ShellRunResult>();
  const third = deferred<ShellRunResult>();
  const launches: ShellExecSpec[] = [];
  // The second command finishes while the first and the other session remain active.
  h.services.shell.execute = async (spec) => {
    launches.push(spec);
    if (launches.length === 1) return { result: () => first.promise };
    if (launches.length === 2) return { result: async () => success };
    running.resolve();
    return { result: () => third.promise };
  };
  const a1 = h.run('a1');
  const a2 = h.run('a2');
  const b1 = h.run('b1', other);
  await running.promise;
  await a2;
  h.pushed.length = 0;
  repushInlineShells(h.state, 'session-a');
  assert.deepEqual(h.records().map((record) => [record.submissionId, record.state]), [['a1', 'running']]);
  h.pushed.length = 0;
  repushInlineShells(h.state, 'session-b');
  assert.deepEqual(h.records().map((record) => [record.submissionId, record.state]), [['b1', 'running']]);
  const [firstSpec, secondSpec, thirdSpec] = launches;
  assert.notEqual(firstSpec?.signal, secondSpec?.signal);
  abortInlineShellForSession(h.state, 'session-a');
  assert.equal(firstSpec?.signal?.aborted, true);
  assert.equal(secondSpec?.signal?.aborted, false);
  assert.equal(thirdSpec?.signal?.aborted, false);
  first.resolve({ ...success, aborted: true, exitCode: null, signal: 'SIGTERM' });
  third.resolve(success);
  await Promise.all([a1, b1]);
  assert.deepEqual(h.records().filter((record) => record.state !== 'running').map((record) => [
    record.sessionId, record.submissionId, record.state,
  ]), [['session-a', 'a1', 'cancelled'], ['session-b', 'b1', 'success']]);
});

for (const duringTeardown of [false, true]) {
  test(`cancels a command while waiting for the working directory (teardown=${duringTeardown})`, async () => {
    const h = makeHarness();
    const prep = deferred<AbortSignal>();
    const finishPrep = deferred<string>();
    h.services.workingDirectory.ensure = (_agent, signal) => {
      prep.resolve(signal);
      return finishPrep.promise;
    };
    const run = h.run('preparing');
    const signal = await prep.promise;
    if (duringTeardown) h.state.disposed = true;
    let drained = false;
    const stopped = duringTeardown ? stopInlineShells(h.state).then(() => { drained = true; }) : undefined;
    if (!duringTeardown) abortInlineShellForSession(h.state, 'session-a');
    assert.equal(signal.aborted, true);
    await Promise.resolve();
    assert.equal(drained, false);
    finishPrep.resolve('/tmp/work');
    await run;
    await stopped;
    assert.equal(drained, duringTeardown);
    assert.deepEqual(h.specs, []);
    assert.deepEqual(h.records().map((record) => record.state), duringTeardown ? ['running'] : ['running', 'cancelled']);
    assert.equal(h.injected.length, 1);
    assert.partialDeepStrictEqual(h.injected[0], { meta: { 'dsh-build/shell': { state: 'cancelled' } } });
  });
}

test('reports a synchronous inbox write failure without losing the execution result', async () => {
  const h = makeHarness();
  h.agent.inject = () => { throw new Error('fixture rejected inbox write'); };
  await h.run('write-failure');
  const record = h.records().at(-1);
  assert.equal(record?.state, 'success');
  assert.equal(record.stdout, success.stdout.text);
  assert.ok(record.errorMessage);
  assert.match(h.warnings[0] ?? '', /fixture rejected inbox write/);
});

test('an old checkpoint protects a Shell draft without authorizing a new delivery', async t => {
  const h = makeHarness();
  await h.run('first');
  const message = h.injected[0]!;
  const ctx = new Context();
  t.after(() => ctx.fiber.dispose());
  const session = await testSession(ctx, 'shell-exit');
  session.append('agent/inbox/spliced', { target: 'next-step', start: 0, inserted: [message] });
  appendPluginRecord(session, 'plugin:dsh-build/pending-shell', [message.id]);
  session.append('agent/inbox/spliced', { target: 'next-step', start: 0,
    removedCount: 1, inserted: [], outcome: 'canceled' });
  const history = session.snapshotEvents();
  assert.equal(hasShellRecord(history), true);
  assert.deepEqual(pendingShellCheckpoint(history, 0)?.data, [message.id]);
  assert.deepEqual([...shellDeliveries(history, 0, { nextTurn: [], nextStep: [] })], [[message.id, 'withdrawn']]);
  assert.equal(pendingShellCheckpoint(history, history.length), undefined);
  assert.equal(session.seq, history.length);
});

test('reopening reads the original shell message and never replays the command or checkpoint', async t => {
  const h = makeHarness();
  await h.run('once');
  const message = h.injected[0]!;
  const ctx = new Context();
  t.after(() => ctx.fiber.dispose());
  const session = await testSession(ctx, 'shell-reopen');
  const inbox = { nextTurn: [] as UserMessage[], nextStep: [] as UserMessage[] };
  const read = (inherited = 0) => shellDeliveries(session.snapshotEvents(), inherited, inbox);
  appendPluginRecord(session, 'plugin:dsh-build/pending-shell', ['legacy', message.id]);
  assert.equal(read().get('legacy'), 'unknown');
  assert.equal(read().get(message.id), 'unknown');
  session.append('agent/inbox/spliced', { target: 'next-step', start: 0, inserted: [message] });
  inbox.nextStep.push(message);
  assert.equal(read().get(message.id), 'queued');
  inbox.nextStep.pop();
  session.append('agent/inbox/spliced', { target: 'next-step', start: 0, removedCount: 1, inserted: [] });
  assert.equal(read().get(message.id), 'claimed');
  session.append('agent/inbox/spliced', { target: 'next-turn', start: 0, inserted: [message] });
  inbox.nextTurn.push(message);
  assert.equal(read().get(message.id), 'queued');
  inbox.nextTurn.pop();
  session.append('agent/inbox/spliced', { target: 'next-turn', start: 0, removedCount: 1, inserted: [], outcome: 'canceled' });
  assert.equal(read().get(message.id), 'withdrawn');
  assert.equal(read(session.snapshotEvents().length).size, 0);
  assert.equal(h.specs.length, 1);
  assert.equal(h.injected.length, 1);
});

test('shell failures sanitize control characters and suppress sensitive diagnostics in both receipts', async () => {
  for (const message of ['bad\u202emessage\u200b\x9d', 'token=hidden-fixture', 'a'.repeat(17000)]) {
    const h = makeHarness();
    h.services.shell.resolve = () => { throw new Error(message); };
    await h.run('failed');
    assert.equal(h.records().at(-1)?.state, 'dropped');
    const reason = h.records().at(-1)?.errorMessage;
    assert.ok(reason && reason.length < 128);
    assert.deepEqual(h.pushed.at(-1)?.payload, { submissionId: 'failed', reason });
    assert.doesNotMatch(JSON.stringify([h.pushed, h.warnings]), /[\x9d\u202e\u200b]|hidden-fixture/);
  }
});
