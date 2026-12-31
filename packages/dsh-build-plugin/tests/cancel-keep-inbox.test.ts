import { test } from 'node:test';
import assert from 'node:assert/strict';
import type { Context, Logger } from '@deepseek-ai/cordis';
import type { AgentHandle } from '@deepseek-ai/dsh-agent';
import { handleAction, type RuntimeState } from '../src/index.js';
import { setUiLocale } from '../src/i18n.js';
import { AgentTransitionCoordinator } from '../src/runtime/agent-transition.js';
import { sessionWaitingSessionIds } from '../src/runtime/session-badges.js';
import type { PresentationEvent, TuiAction } from '../src/types.js';
import { bindTestWindow, windowOf } from './helpers/window.js';

setUiLocale('zh');
const row = (id: string, kind = 'user') => ({ id, source: { kind }, content: [{ type: 'text', text: id }] });
const resume = { type: 'queue-resume-unclaimed', sessionId: 'session-1', generation: 0 } as const;

function harness(nextTurn = [row('B'), row('C')], nextStep: ReturnType<typeof row>[] = []) {
  const calls: unknown[] = [];
  const events: PresentationEvent[] = [];
  const session = { id: resume.sessionId, header: { id: resume.sessionId }, seq: 1, snapshotEvents: () => [] };
  const agent = {
    id: session.id, session, status: 'running',
    inbox: {
      nextStep, nextTurn,
      remove: () => calls.push('remove'), splice: () => calls.push('splice'), append: () => calls.push('append'),
    },
    cancel: (...args: unknown[]) => calls.push(['cancel', ...args]),
    followup: () => calls.push('followup'), steer: () => calls.push('steer'), send: () => calls.push('send'),
    whenIdle: async () => { calls.push('wait'); },
    wake: () => { calls.push('wake'); agent.status = 'running'; },
  };
  const state = {
    disposed: false, inputStopped: false, sessions: {}, tuiReady: true, restartBusy: false,
    transitionCoordinator: new AgentTransitionCoordinator(),
    deliveredWindow: { sessionId: session.id, generation: 0 },
    native: { pushEvents: (batch: PresentationEvent[]) => events.push(...batch) },
  } as unknown as RuntimeState;
  bindTestWindow(state, { handle: { agent } as unknown as AgentHandle });
  const ctx = { get: () => undefined } as unknown as Context;
  const logger = { info() {}, warn() {}, error() {}, debug() {} } as unknown as Logger;
  const act = (action: TuiAction) => handleAction(ctx, {} as Parameters<typeof handleAction>[1], state, logger, action);
  return { state, agent, calls, events, act };
}

test('停止只取消本轮，未自动继续或改写混排队列，用户请求继续只唤醒一次', async () => {
  const rows = [row('context', 'context'), row('B'), row('C'), row('shell', 'dsh-build')];
  const { agent, act, calls, events } = harness([...rows]);
  act({ type: 'cancel', sessionId: agent.id });
  agent.status = 'idle';
  await new Promise<void>(resolve => setImmediate(resolve));
  assert.deepEqual(calls, [['cancel', { kind: 'user' }, { keepInbox: true }]]);
  act(resume);
  act(resume);
  assert.deepEqual(calls.slice(1), ['wake']);
  assert.equal(agent.inbox.nextTurn.length, rows.length);
  rows.forEach((item, i) => assert.strictEqual(agent.inbox.nextTurn[i], item));
  assert.ok(events.some(e => e.kind === 'submission_queue' && (e.payload as { wake?: string }).wake === 'requested'));
});

test('仅有下一步输入仍可继续，空队、只有上下文或未结束的回合不唤醒', () => {
  for (const nextStep of [[], [row('context', 'dsh-build')], [row('steer')]]) {
    const { agent, act, calls } = harness([], nextStep);
    act(resume);
    assert.deepEqual(calls, []);
    agent.status = 'idle';
    act(resume);
    assert.deepEqual(calls, nextStep[0]?.id === 'steer' ? ['wake'] : []);
  }
});

test('准备慢项时合并继续请求，交接前重查实例、停止代次、窗口、真实队列', async () => {
  for (const change of ['none', 'agent', 'generation', 'empty', 'stop', 'disposed'] as const) {
    const { agent, state, act, calls, events } = harness();
    agent.status = 'idle';
    let release!: () => void;
    const gate = new Promise<void>(resolve => { release = resolve; });
    windowOf(state)!.submitLane.enqueue(() => true, () => gate, error => assert.fail(String(error)), undefined, { id: 'file' });
    act(resume);
    act(resume);
    assert.deepEqual(calls, []);
    if (change === 'agent') bindTestWindow(state, { handle: { agent: { ...agent } } as unknown as AgentHandle });
    if (change === 'generation') state.deliveredWindow = { sessionId: agent.id, instance: windowOf(state)!.instance, generation: 1 };
    if (change === 'empty') agent.inbox.nextTurn.length = 0;
    if (change === 'stop') act({ type: 'cancel' });
    if (change === 'disposed') state.disposed = true;
    release();
    await windowOf(state)!.submitLane.whenIdle();
    assert.equal(calls.filter(call => call === 'wake').length, change === 'none' ? 1 : 0, change);
    if (change === 'stop' || change === 'generation') {
      const expected = change === 'stop' ? '已再次停止，按 r 可继续' : '队列操作来自旧窗口，已忽略';
      assert.ok(events.some(event => event.kind === 'command_result'
        && (event.payload as { text: string }).text === expected), change);
    }
  }
});

test('切走时已接收的继续请求只唤醒原会话，已释放的原实例不会被唤醒', async () => {
  for (const released of [false, true]) {
    const { state, agent, act, calls, events } = harness();
    const entry = windowOf(state)!;
    agent.status = 'idle';
    let release!: () => void;
    const gate = new Promise<void>(resolve => { release = resolve; });
    entry.submitLane.enqueue(() => true, () => gate, error => assert.fail(String(error)), undefined, { id: 'file' });
    act(resume);
    act(resume);
    const next = bindTestWindow(state, { sessionId: 'B', handle: {
      agent: { ...agent, id: 'B', inbox: { nextStep: [], nextTurn: [] }, wake: () => assert.fail('wrong driver') },
    } })!;
    state.deliveredWindow = { sessionId: 'B', instance: next.instance, generation: 1 };
    events.length = 0;
    assert.deepEqual([...sessionWaitingSessionIds(state)], [entry.sessionId]);
    if (released) state.liveSessions!.delete(entry.sessionId);
    release();
    await entry.submitLane.whenIdle();
    assert.deepEqual(calls, released ? [] : ['wake']);
    assert.deepEqual(events, []);
    agent.inbox.nextTurn.length = 0;
    assert.deepEqual([...sessionWaitingSessionIds(state)], []);
  }
});

test('wake 在维护期返回后仍锁定，同一请求不重复唤醒', () => {
  const { agent, calls, act, events } = harness();
  agent.status = 'idle';
  agent.wake = () => { calls.push('wake'); };
  act(resume);
  act(resume);
  assert.deepEqual(calls, ['wake']);
  const queues = events.filter(event => event.kind === 'submission_queue');
  assert.equal((queues.at(-1)?.payload as { wake?: string })?.wake, 'requested');
});

test('停止收尾中只记一次明确请求，复核前恢复工作或再次停止均不补唤醒', async () => {
  for (const change of ['none', 'empty', 'new stop', 'invalid window', 'external turn'] as const) {
    const { state, agent, calls, act, events } = harness();
    let resolve!: () => void;
    const idle = new Promise<void>(finish => { resolve = finish; });
    agent.whenIdle = () => idle;
    act({ type: 'cancel' });
    act(resume);
    act(resume);
    assert.equal(calls.includes('wake'), false);
    assert.ok(events.some(event => event.kind === 'submission_queue'
      && (event.payload as { activity?: string }).activity === 'stopping'));
    if (change === 'empty') agent.inbox.nextTurn.length = 0;
    if (change === 'new stop') act({ type: 'cancel' });
    if (change === 'invalid window') state.deliveredWindow = null;
    if (change === 'external turn') windowOf(state)!.submitLane.turnStarted(windowOf(state)!.handle.agent);
    agent.status = 'idle';
    resolve();
    await new Promise<void>(resolve => setImmediate(resolve));
    assert.equal(calls.filter(call => call === 'wake').length, change === 'none' ? 1 : 0, change);
  }
});

test('stop aborts the inline shell owned by this agent only and simultaneous wake errors do not retry', () => {
  const { state, agent, act, calls, events } = harness();
  const shell = new AbortController();
  const other = new AbortController();
  state.inlineShells = new Map([
    ['current', { sessionId: agent.id, controller: shell }],
    ['other', { sessionId: 'other', controller: other }],
  ]) as NonNullable<RuntimeState['inlineShells']>;
  act({ type: 'cancel', sessionId: 'other' });
  assert.equal(calls.length, 0);
  act({ type: 'cancel', sessionId: agent.id });
  assert.deepEqual(calls.slice(), [['cancel', { kind: 'user' }, { keepInbox: true }]]);
  assert.ok(shell.signal.aborted && !other.signal.aborted);
  agent.status = 'idle';
  agent.wake = () => { calls.push('wake'); throw new Error('notification failed'); };
  act(resume);
  act(resume);
  assert.equal(calls.filter(c => c === 'wake').length, 1);
  assert.partialDeepStrictEqual(events.filter(e => e.kind === 'submission_queue').at(-1)?.payload,
    { activity: 'stopped', wake: 'unknown' });
  agent.status = 'running';
  windowOf(state)!.submitLane.turnStarted(windowOf(state)!.handle.agent);
  agent.status = 'idle';
  act(resume);
  assert.equal(calls.filter(c => c === 'wake').length, 2, 'a new turn releases the previous request');
});

test('synchronous turn start acknowledges the wake on the queue and an idle transition releases it', () => {
  const { state, agent, act, events, calls } = harness();
  agent.status = 'idle';
  agent.wake = () => {
    calls.push('wake');
    agent.status = 'running';
    windowOf(state)!.submitLane.turnStarted(windowOf(state)!.handle.agent);
  };
  act(resume);
  act(resume);
  assert.deepEqual(calls.slice(), ['wake']);
  assert.partialDeepStrictEqual(events.filter(e => e.kind === 'submission_queue').at(-1)?.payload,
    { activity: 'running', wake: 'requested' });
  assert.equal(events.filter(e => e.kind === 'command_result').length, 0);
  agent.status = 'idle';
  act(resume);
  assert.deepEqual(calls, ['wake', 'wake']);
});
