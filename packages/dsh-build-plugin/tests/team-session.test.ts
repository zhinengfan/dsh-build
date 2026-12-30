import { test } from 'node:test';
import assert from 'node:assert/strict';
import type { Context } from '@deepseek-ai/cordis';
import type { Agent } from '@deepseek-ai/dsh-agent';
import { SessionId, type SessionEvent } from '@deepseek-ai/dsh-session';

import { handleAction } from '../src/index.js';
import { bindTestWindow } from './helpers/window.js';
import type { RuntimeState } from '../src/runtime/state.js';
import { PresentationProjector } from '../src/projection.js';
import { projectionRead } from './helpers/projections.js';
import { explicitResume, readTeamProjection, verifyExplicitResume } from '../src/runtime/team-session.js';
import { WorkSurfaceBridge, type SubagentSurface } from '../src/runtime/work-surfaces.js';
import { setUiLocale } from '../src/i18n.js';
import type { PresentationEvent } from '../src/types.js';

test('team tasks never expose the last good prefix of a stopped projection', () => {
  const team = { enabled: true, tasks: [] };
  const cut = { ...projectionRead({ agentTeam: team }, 3), error: new Error('another unit stopped') };
  const agent = { session: {}, ctx: { get: () => ({ getProjections: () => cut }) } } as unknown as Agent;
  const meta = cut.meta.agentTeam!;
  assert.equal(readTeamProjection(agent), team);
  meta.error = true;
  assert.equal(readTeamProjection(agent), undefined);
  meta.error = false;
  meta.seq = 1;
  assert.equal(readTeamProjection(agent), undefined);
  meta.seq = 3;
  assert.equal(readTeamProjection(agent), team);
  meta.registered = false;
  assert.equal(readTeamProjection(agent), undefined);
});

test('explicit resume uses the application args and verifies an ordinary Session address', async () => {
  assert.equal(explicitResume([]), undefined);
  assert.equal(explicitResume(['--resume', 'session-r']), 'session-r');
  assert.equal(explicitResume(['--resume=session-r']), 'session-r');
  for (const args of [['--resume'], ['--resume='], ['--resume', '--resume'], ['--resume', 'a', 'b']]) {
    assert.throws(() => explicitResume(args), /--resume <session-id>/);
  }
  let released = 0;
  const ctx = {
    get: () => ({
      observeSession: async (id: string) => ({
        header: { id, ...(id === 'child' ? { origin: 'subagent' } : {}) },
        [Symbol.dispose]: () => { released += 1; },
      }),
    }),
  } as unknown as Context;
  await verifyExplicitResume(ctx, 'session-r');
  await assert.rejects(verifyExplicitResume(ctx, 'child'), /root session.*\/team/);
  assert.equal(released, 2);
});

function fixture(history: readonly SessionEvent[] = []) {
  const root = { session: { id: SessionId('root') } } as Agent;
  const requests: Parameters<NonNullable<SubagentSurface['prompt']>>[0][] = [];
  const interruptions: string[] = [];
  const events: PresentationEvent[] = [];
  let enabled = false;
  let beforeFlush: (() => Promise<void>) | undefined;
  let admit: (() => Promise<void>) | undefined;
  const bridge = new WorkSurfaceBridge({
    sessionId: 'root',
    generation: 7,
    agent: root,
    agents: { get: id => id === root.session.id ? root : undefined },
    subagents: {
      listDescendants: async () => ['one', 'two'].map(id => ({
        kind: 'child', mode: 'continuable', activity: 'inactive',
        hasChildren: false, depth: 1, id, parentId: 'root',
      })),
      rootOf: () => root,
      prompt: async (request) => {
        requests.push(request);
        await admit?.();
        return { messageId: 'host-message' };
      },
      interrupt: () => { throw new Error('use human interrupt'); },
      interruptByUser: child => {
        interruptions.push(child);
        return { accepted: true };
      },
    },
    sessionQuery: {
      readSession: async () => ({ events: [] }),
      observeSession: async id => ({ header: { id }, events: history, [Symbol.dispose]() {} }),
    },
    team: {
      setEnabled: async (_agent, value) => {
        enabled = value;
        await beforeFlush?.();
      },
    },
    teamProjection: () => ({
      enabled,
      tasks: [{
        id: '1', subject: 'Retained task', description: '', status: 'pending',
        ready: false, blockedBy: ['2'], writeScopeWarnings: [],
      }],
    }),
    projector: () => new PresentationProjector(),
    live: () => true,
    push: event => events.push(event),
  });
  return {
    bridge, events, requests, interruptions,
    setFlush: (flush: typeof beforeFlush) => { beforeFlush = flush; },
    setAdmission: (handler: typeof admit) => { admit = handler; },
  };
}

const window = { sessionId: 'root', generation: 7 };
const msg = (childSessionId: string, submissionId: string) => ({
  type: 'member-submit' as const,
  ...window, childSessionId, submissionId, text: 'member input',
});

test('early member refusals settle claimed submissions, including after disposal', async () => {
  const { bridge, requests, events } = fixture();
  const receipts: PresentationEvent[] = [];
  const settle = (event: PresentationEvent) => { receipts.push(event); };
  await bridge.memberAction({ ...msg('one', 'generation'), generation: 6 }, settle);
  await bridge.memberAction({ ...msg('one', 'session'), sessionId: 'previous' }, settle);
  bridge.dispose();
  await bridge.memberAction({ ...msg('one', 'disposed'), type: 'member-rename' }, settle);
  assert.deepEqual(receipts.map(({ kind, payload }) => {
    assert.ok(payload && typeof payload === 'object' && !Array.isArray(payload));
    assert.ok(payload.reason);
    return [kind, payload.childSessionId, payload.submissionId, payload.accepted];
  }), ['generation', 'session', 'disposed'].map(id => ['member_receipt', 'one', id, false]));
  assert.deepEqual(requests, []);
  assert.equal(events.some(event => event.kind === 'member_receipt'), false);
});

test('cold member submission never targets root and an in-flight receipt stays with its original member', async () => {
  const { bridge, requests, events, setAdmission, interruptions } = fixture();
  await bridge.start();
  await bridge.memberAction(msg('one', 'before-open'));
  assert.equal(requests.length, 0);
  await bridge.openTranscript('one');
  await bridge.memberAction({ ...msg('one', 'wrong-window'), generation: 6 });
  await bridge.memberAction(msg('root', 'root'));
  assert.equal(requests.length, 0);
  let finish = () => {};
  const pending = new Promise<void>(resolve => { finish = resolve; });
  setAdmission(() => pending);
  const sending = bridge.memberAction({
    ...msg('one', 'one-pending'), scope: 'steer', images: [{ mediaType: 'image/png', data: 'test' }],
  });
  await bridge.openTranscript('two');
  await bridge.memberAction({ type: 'member-cancel', ...window, childSessionId: 'one' });
  await bridge.memberAction({ type: 'member-cancel', ...window, childSessionId: 'two' });
  finish();
  await sending;
  assert.equal(requests.length, 1);
  assert.equal(requests[0]?.childSessionId, 'one');
  assert.equal(requests[0]?.delivery, 'steer');
  assert.deepEqual(requests[0]?.content.map(part => part.type), ['text', 'image']);
  assert.deepEqual(interruptions, ['two']);
  assert.deepEqual(events.filter(event => event.kind === 'member_receipt').at(-1)?.payload, {
    ...window, childSessionId: 'one', submissionId: 'one-pending', accepted: true, messageId: 'host-message',
  });
  bridge.dispose();
});

test('host capacity and structured result refusals return the exact member draft identity', async () => {
  const { bridge, requests, events, setAdmission } = fixture();
  await bridge.start();
  await bridge.openTranscript('one');
  for (const [code, reason] of [
    ['ACTIVATION_LIMIT_REACHED', 'Capacity reached'],
    ['INPUT_CLOSED', 'Structured result has closed member input'],
  ]) {
    setAdmission(async () => {
      throw new Error('subagent prompt failed', { cause: Object.assign(new Error(reason), { code }) });
    });
    await bridge.memberAction(msg('one', code!));
    assert.deepEqual(events.filter(event => event.kind === 'member_receipt').at(-1)?.payload, {
      ...window, childSessionId: 'one', submissionId: code, accepted: false, reason,
    });
  }
  setAdmission(undefined);
  await bridge.memberAction(msg('one', 'retry'));
  assert.deepEqual(requests.map(request => request.delivery), ['queue', 'queue', 'queue']);
  bridge.dispose();
});

test('a lost member response after invoking the host is unknown and never retried', async () => {
  const { bridge, requests, events, setAdmission } = fixture();
  await bridge.start();
  await bridge.openTranscript('one');
  setAdmission(async () => { throw new Error('response lost'); });
  await bridge.memberAction(msg('one', 'ambiguous'));
  assert.deepEqual(events.filter(event => event.kind === 'member_receipt').at(-1)?.payload, {
    ...window, childSessionId: 'one', submissionId: 'ambiguous', acceptance: 'unknown', reason: 'response lost',
  });
  assert.equal(requests.length, 1);
  bridge.dispose();
});

test('Team retry flushes the actual appended mode and historical tasks remain available', async () => {
  const { bridge, events, setFlush } = fixture();
  await bridge.start();
  setFlush(async () => { throw new Error('disk unavailable'); });
  await bridge.memberAction({ type: 'team-mode', ...window, scope: 'enable' });
  await bridge.refresh(false);
  assert.match(JSON.stringify(events.at(-1)?.payload), /"enabled":true/);
  assert.match(JSON.stringify(events.at(-1)?.payload), /"saveError":"disk unavailable"/);
  setFlush(undefined);
  await bridge.memberAction({ type: 'team-mode', ...window, scope: 'enable' });
  await bridge.refresh(false);
  assert.doesNotMatch(JSON.stringify(events.at(-1)?.payload), /saveError/);
  await bridge.memberAction({ type: 'team-mode', ...window, scope: 'disable' });
  await bridge.refresh(false);
  assert.match(JSON.stringify(events.at(-1)?.payload), /"enabled":false/);
  assert.match(JSON.stringify(events.at(-1)?.payload), /Retained task/);
  bridge.dispose();
});


test('job stop and member interrupt receipts are distinct and localized', async () => {
  const pushed: PresentationEvent[] = [];
  const job = {
    id: 'j1', kind: 'bash', label: 'sleep 60', status: 'running',
    owner: SessionId('root'), startedAt: 1, output: { total: 0, earliest: 0 },
  };
  const jobs = [job, { ...job, id: 'j2' }];
  const bridge = new WorkSurfaceBridge({
    sessionId: 'root',
    generation: 7,
    agent: { session: { id: SessionId('root') } } as unknown as Agent,
    jobs: {
      list: () => jobs,
      get: (id: string) => jobs.find(item => item.id === id),
      kill: () => 'requested' as const,
      events: { subscribe: () => () => undefined },
      attachController: () => () => undefined,
    } as never,
    subagents: {
      listDescendants: async () => [{
        kind: 'child', id: 'child', mode: 'continuable', label: 'worker',
        activity: 'running', hasChildren: false, depth: 1, parentId: 'root',
      }],
      interrupt: () => undefined,
      interruptByUser: () => ({ accepted: true }),
    },
    projector: () => new PresentationProjector(),
    push: event => pushed.push(event),
    live: () => true,
  });
  await bridge.start();
  setUiLocale('zh');
  bridge.kill('j1');
  bridge.interrupt('child');
  const notices = () => pushed
    .filter(event => event.kind === 'work_surface_notice')
    .map(event => (event.payload as { message: string }).message);
  assert.deepEqual(notices().slice(0, 2), ['已请求终止作业', '已请求打断回合']);
  assert.notEqual(notices()[0], notices()[1]);
  setUiLocale('en');
  bridge.kill('j1');
  assert.equal(notices().length, 2, 'a pending request is not sent again');
  bridge.kill('j2');
  bridge.interrupt('child');
  assert.deepEqual(notices().slice(2, 4), ['Job stop requested', 'Interrupt turn requested']);
  setUiLocale('zh');
  bridge.dispose();
});

test('cold member quote checks the open transcript and never submits or follows a switch', async () => {
  const { bridge, requests, events } = fixture([
    { seq: 1, time: 1, type: 'user/message', data: { content: [{ type: 'text', text: '成员' }] } } as never,
  ]);
  await bridge.start();
  await bridge.openTranscript('one');
  const state = { deliveredWindow: window, tuiReady: true,
    native: { pushEvents(batch: PresentationEvent[]) { events.push(...batch); } },
  } as unknown as RuntimeState;
  bindTestWindow(state, { sessionId: 'root', workSurfaces: bridge });
  const quote = () => handleAction({} as never, { batchDelayMs: 0 }, state, {} as never, {
    ...window, type: 'message-quote', childSessionId: 'one', text: '员', fromSeq: 1,
    requestId: 'member-q', view: 'member:1', values: { startByte: 3, endByte: 6 },
  });
  quote();
  await new Promise(resolve => setImmediate(resolve));
  quote();
  await bridge.openTranscript('two');
  await new Promise(resolve => setImmediate(resolve));
  const results = events.filter(e => e.kind === 'composer_quote_result');
  assert.deepEqual(results.map(e => {
    const payload = e.payload;
    assert.ok(payload && typeof payload === 'object' && 'ok' in payload);
    assert.equal(payload.childSessionId, 'one');
    return payload.ok;
  }), [true, false]);
  assert.equal(requests.length, 0);
  bridge.dispose();
});
