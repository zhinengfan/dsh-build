import { test } from 'node:test';
import assert from 'node:assert/strict';
import type { Context } from '@deepseek-ai/cordis';
import type { Agent } from '@deepseek-ai/dsh-agent';
import { SessionId, type SessionEvent } from '@deepseek-ai/dsh-session';
import { SubagentRunId } from '@deepseek-ai/dsh-subagent';

import { handleAction } from '../src/index.js';
import { bindTestWindow } from './helpers/window.js';
import type { RuntimeState } from '../src/runtime/state.js';
import { PresentationProjector } from '../src/projection.js';
import { projectionRead } from './helpers/projections.js';
import { explicitResume, readTeamProjection, verifyExplicitResume, teamRoster, memberDescriptor, MemberRuns } from '../src/runtime/team-session.js';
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

function descriptor(provider: 'fork' | 'spawn', mode = 'continuable', seq = 0): SessionEvent {
  return { type: 'subagent/descriptor', seq, time: 0, data: { version: 3, provider, mode, label: 'worker' } } as never;
}

function fixture(history: readonly SessionEvent[] = []) {
  const root = { session: { id: SessionId('root') } } as Agent;
  const requests: Parameters<NonNullable<SubagentSurface['prompt']>>[0][] = [];
  const interruptions: string[] = [];
  const events: PresentationEvent[] = [];
  let enabled = false;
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
      interrupt: child => { interruptions.push(child); },
    },
    sessionQuery: {
      readSession: async () => ({ events: [] }),
      observeSession: async id => ({
        header: { id, parentSession: 'root', origin: 'subagent' }, inheritedEventCount: 0,
        events: [descriptor('spawn'), ...history], [Symbol.dispose]() {},
      }),
    },
    team: {
      setEnabled: async (_agent, value) => {
        enabled = value;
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
  assert.deepEqual(interruptions, [], 'even an open cold child has no live turn to interrupt');
  assert.deepEqual(events.filter(event => event.kind === 'member_receipt').at(-1)?.payload, {
    ...window, childSessionId: 'one', submissionId: 'one-pending', accepted: true, messageId: 'host-message',
  });
  bridge.dispose();
});

test('host capacity and continuation refusals return the exact member draft identity', async () => {
  const { bridge, requests, events, setAdmission } = fixture();
  await bridge.start();
  await bridge.openTranscript('one');
  for (const [code, reason] of [
    ['ACTIVATION_LIMIT_REACHED', 'Capacity reached'],
    ['NOT_RESUMABLE', 'Target has no resumable session'],
    ['CONTINUATION_UNAVAILABLE', 'Continuation unavailable'],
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
  assert.deepEqual(requests.map(request => request.delivery), ['queue', 'queue', 'queue', 'queue']);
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

test('job stop and member interrupt receipts are distinct and localized', async () => {
  const pushed: PresentationEvent[] = [];
  const job = {
    id: 'j1', kind: 'bash', label: 'sleep 60', status: 'running',
    owner: SessionId('root'), startedAt: 1, output: { total: 0, earliest: 0 },
  };
  const jobs = [job, { ...job, id: 'j2' }];
  const root = { session: { id: SessionId('root') } } as Agent;
  const child = { session: { id: SessionId('child') }, status: 'running' } as Agent;
  const bridge = new WorkSurfaceBridge({
    sessionId: 'root',
    generation: 7,
    agent: root, agents: { get: id => id === 'root' ? root : child },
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
      rootOf: () => root,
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

test('the catalog counts local child session IDs once, including one-shot histories, apart from external executions', () => {
  const base = { kind: 'child', activity: 'inactive', hasChildren: false, mode: 'continuable',
    label: 'same', parentId: 'root', depth: 1 } as const;
  const { entries, counts } = teamRoster('root', [
    { ...base, id: 'root' }, { ...base, id: 'a' }, { ...base, id: 'a' },
    { ...base, id: 'b', parentId: 'a', depth: 2 }, { ...base, id: 'once', mode: 'one-shot' },
    { ...base, id: 'remote', mode: 'external' },
    { kind: 'diagnostic', reason: 'unsupported', id: 'old', parentId: 'root', depth: 1 },
  ]);
  assert.deepEqual([...entries.keys()], ['a', 'b', 'once', 'remote', 'old']);
  assert.deepEqual(counts, { members: 3, oneShot: 1, external: 1 });
});

test('a child must own its descriptor past the fork seed and match its direct parent', () => {
  const cut = {
    header: { id: 'nested', parentSession: 'first' }, inheritedEventCount: 1,
    events: [descriptor('spawn'), descriptor('fork', 'continuable', 1)], [Symbol.dispose]() {},
  };
  assert.equal(memberDescriptor(cut, 'first')?.provider, 'fork');
  assert.equal(memberDescriptor(cut, 'other'), undefined);
  assert.equal(memberDescriptor({ ...cut, inheritedEventCount: 2 }, 'first'), undefined);
  assert.equal(memberDescriptor({ ...cut, inheritedEventCount: -1 }, 'first'), undefined);
  assert.equal(memberDescriptor({ ...cut, inheritedEventCount: undefined }, 'first'), undefined);
  assert.equal(memberDescriptor({ ...cut, events: [descriptor('spawn')], inheritedEventCount: 0 }, 'first')?.provider, 'spawn');
});

test('run outcomes retain partial output, omit invented text and cannot migrate to a newer run', () => {
  const runs = new MemberRuns();
  for (const stopReason of ['completed', 'aborted', 'max-tokens', 'refusal', 'error'] as const) {
    const edge = { provider: 'fork', id: SessionId('child'), parentSessionId: SessionId('root'), runId: SubagentRunId(stopReason), local: true };
    const output = stopReason === 'refusal' ? [] : [{ type: 'text' as const, text: 'actual text' }];
    runs.record(edge);
    assert.equal(runs.get('child')?.result, undefined);
    runs.record({ ...edge, stopReason, lastAssistantMessage: output });
    assert.deepEqual(runs.get('child')?.result, output.length
      ? { stopReason, text: 'actual text', hasOutput: true }
      : { stopReason, hasOutput: false });
    assert.equal(runs.record(edge), false);
  }
  const next = { provider: 'fork', id: SessionId('child'), parentSessionId: SessionId('root'), runId: SubagentRunId('later'), local: true };
  runs.record(next);
  assert.equal(runs.record({ ...next, runId: SubagentRunId('error'), stopReason: 'error' }), false);
  assert.equal(runs.get('child')?.result, undefined);
});

test('member write and stop require a live owner and stop requires an actual turn, even after opening', async () => {
  for (const mode of ['continuable', 'one-shot', 'external'] as const) {
    const root = { session: { id: SessionId('root') }, ctx: { on: () => () => {} } } as unknown as Agent;
    const child = { session: { id: SessionId('child'), snapshotEvents: () => [] }, status: 'running',
      ctx: { get: () => undefined, on: () => () => {} } };
    const events: PresentationEvent[] = [];
    const calls: string[] = [];
    let owned = true;
    let listed = true;
    let descriptorReady = false;
    const bridge = new WorkSurfaceBridge({
      ...window, agent: root, agents: { get: id => id === 'child' ? child as unknown as Agent : root },
      subagents: {
        rootOf: agent => agent === root || owned ? root : agent,
        listDescendants: async () => {
          if (!listed) throw new Error('catalog gone');
          return [{ kind: 'child', mode, id: 'child', parentId: 'root', depth: 1,
            activity: 'running', hasChildren: false }];
        },
        prompt: async r => { calls.push('prompt ' + r.childSessionId); return { messageId: 'child-message' }; },
        interrupt: (id, authority) => { assert.deepEqual(authority, { kind: 'ancestor', agent: root }); calls.push('stop ' + id); },
      },
      sessionQuery: {
        readSession: async () => ({ events: [] }),
        observeSession: async id => ({
          header: { id, parentSession: 'root' }, inheritedEventCount: 0,
          events: !descriptorReady || mode === 'external' ? [] : [descriptor('spawn', mode)], [Symbol.dispose]() {},
        }),
      },
      projector: () => new PresentationProjector(), live: () => true, push: e => events.push(e),
    });
    await bridge.start();
    await bridge.openTranscript('child');
    const transcript = () => events.filter(e => e.kind === 'subagent_transcript').at(-1)?.payload;
    assert.partialDeepStrictEqual(transcript(), { interactive: false });
    descriptorReady = true;
    await bridge.openTranscript('child');
    assert.partialDeepStrictEqual(transcript(), { interactive: mode === 'continuable' });
    const latest = () => JSON.parse(JSON.stringify(events.filter(e => e.kind === 'work_surface_snapshot').at(-1)!.payload)).subagents[0];
    const interactive = mode === 'continuable';
    assert.equal(!!latest().canSend, interactive);
    assert.equal(!!latest().canStop, interactive);
    const exercise = async () => {
      await bridge.memberAction(msg('child', 'submit'));
      await bridge.memberAction({ type: 'member-cancel', ...window, childSessionId: 'child' });
      bridge.interrupt('child');
    };
    await exercise();
    assert.deepEqual(calls, interactive ? ['prompt child', 'stop child', 'stop child'] : []);
    calls.length = 0;
    child.status = 'idle';
    bridge.interrupt('child');
    await new Promise(resolve => setImmediate(resolve));
    await bridge.refresh();
    assert.equal(!!latest().canStop, false);
    bridge.interrupt('child');
    child.status = 'running';
    owned = false;
    await exercise();
    await bridge.refresh();
    assert.equal(!!latest().canSend, false);
    owned = true;
    listed = false;
    await bridge.refresh();
    await exercise();
    assert.deepEqual(calls, []);
    bridge.dispose();
  }
});
