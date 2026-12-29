import { test } from 'node:test';
import assert from 'node:assert/strict';
import type { Context, Logger } from '@deepseek-ai/cordis';
import type { AgentHandle } from '@deepseek-ai/dsh-agent';
import { handleAction, type RuntimeState } from '../src/index.js';
import { setUiLocale } from '../src/i18n.js';
import { SubmitLane } from '../src/runtime/submit-lane.js';
import { SubmissionQueueProjection } from '../src/runtime/submission-queue.js';
import { AgentTransitionCoordinator } from '../src/runtime/agent-transition.js';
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
    submitLane: new SubmitLane(), queueProjection: new SubmissionQueueProjection(),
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
  assert.ok(events.some(e => e.kind === 'command_result' && (e.payload as { text: string }).text === '已请求继续'));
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
    state.submitLane.enqueue(() => true, () => gate, error => assert.fail(String(error)), undefined, { id: 'file' });
    act(resume);
    act(resume);
    assert.deepEqual(calls, []);
    if (change === 'agent') bindTestWindow(state, { handle: { agent: { ...agent } } as unknown as AgentHandle });
    if (change === 'generation') state.deliveredWindow = { sessionId: agent.id, instance: windowOf(state)!.instance, generation: 1 };
    if (change === 'empty') agent.inbox.nextTurn.length = 0;
    if (change === 'stop') act({ type: 'cancel' });
    if (change === 'disposed') state.disposed = true;
    release();
    await state.submitLane.whenIdle();
    assert.equal(calls.filter(call => call === 'wake').length, change === 'none' ? 1 : 0, change);
    if (change === 'stop' || change === 'generation') {
      const expected = change === 'stop' ? '已再次停止，按 r 可继续' : '队列操作来自旧窗口，已忽略';
      assert.ok(events.some(event => event.kind === 'command_result'
        && (event.payload as { text: string }).text === expected), change);
    }
  }
});
