import { test } from 'node:test';
import assert from 'node:assert/strict';
import type { Context } from '@deepseek-ai/cordis';
import { buildSessionHeader, checkSessionLog, SessionId, SessionSeq, type Session, type SessionEvent } from '@deepseek-ai/dsh-session';
import { ReadonlyArraySessionData, type SessionForkOptions } from '@deepseek-ai/dsh-session-data';
import { t } from '../src/i18n.js';
import { PresentationProjector } from '../src/projection.js';
import { canFork, createAgentFork, type ForkKind, type ForkTarget } from '../src/runtime/session-fork.js';
import { agentLoopContext } from './helpers/agent-loop.js';
import { projectionRead } from './helpers/projections.js';

function transcript(reason = 'completed', body = 'answer', tail = 'tool', queue?: string) {
  const events: SessionEvent[] = [];
  function add(type: string, data: unknown, surfaceOp?: string) {
    events.push({ type, data, seq: events.length, time: events.length, ...(surfaceOp ? { surfaceOp } : {}) } as SessionEvent);
  }
  function assistant(step: number, content: unknown[], op = 'append') {
    add('assistant/message', { turn: 1, step, stream: [], message: {
      id: 'a' + step, role: 'assistant', source: { kind: 'model', provider: 'test', model: 'local' }, content,
    } }, op);
  }
  add('turn/start', { turn: 1 });
  add('step/start', { turn: 1, step: 1 });
  const call = { type: 'tool-call', name: 'read', id: 'tool', arguments: '{}' };
  const thought = { type: 'thinking', thinking: 'thinking' };
  if (tail === 'attempt') add('assistant/attempt', { turn: 1, step: 1, stream: [{ type: 'text-delta', index: 0, text: body }] });
  else if (tail === 'thinking') assistant(1, [thought]);
  else if (tail !== 'empty') assistant(1, [{ type: 'text', text: body }, ...(tail === 'tool' ? [call] : [])],
    tail === 'nonappend' ? '' : 'append');
  if (tail === 'tool') {
    add('tool/call', { turn: 1, step: 1, callId: 'tool', name: 'read', arguments: '{}' });
    add('tool/result', { turn: 1, step: 1, message: {
      id: 'result', role: 'tool', toolCallId: 'tool', source: { kind: 'tool', callId: 'tool' }, content: [{ type: 'text', text: 'ok' }],
    } }, 'append');
  }
  add('step/end', { turn: 1, step: 1 });
  if (tail === 'later-thinking') {
    add('step/start', { turn: 1, step: 2 });
    assistant(2, [thought]);
    add('step/end', { turn: 1, step: 2 });
  }
  if (queue) add('agent/inbox/spliced', { target: queue, start: 0, inserted: [{
    id: 'old', role: 'user', source: { kind: 'user' }, content: [{ type: 'text', text: 'old' }],
  }] });
  add('turn/end', { turn: 1, reason: { kind: reason } });
  const boundary = SessionSeq(events.length - 1);
  if (queue) add('agent/inbox/spliced', { target: queue, start: 0, removedCount: 1, inserted: [], outcome: 'canceled' });
  return { events, boundary };
}

function fixture({ events, boundary } = transcript()) {
  const id = SessionId('source');
  const calls: string[] = [];
  const stored: ForkTarget[] = [];
  let requested = boundary;
  const flags = { allow: true, current: true, sameSession: true, change: '' };
  const view = {
    seq: events.length, header: { id }, persistedEventCount: undefined as number | undefined,
    snapshotEvents: () => events,
    fork: async (id: string, options: SessionForkOptions) => {
      calls.push('fork');
      assert.equal(options.at, boundary);
      return { header: { ...options.meta, id } };
    },
  };
  const source = { id, header: view.header, seq: events.length, readonlyView: () => view };
  const services: Record<string, unknown> = {
    sessions: { get: () => flags.sameSession ? source : { ...source } },
    agents: { createFromData: async (data: { header: { id: string } }) => {
      calls.push('handoff');
      assert.equal(data.header.id, stored[0]?.id);
      return { agent: { id: data.header.id, session: { id: data.header.id, header: data.header } } };
    } },
    remoteAccess: { decide: (request: { action: string; resources: unknown[]; args?: unknown }) => {
      assert.equal(request.action, 'session/fork');
      assert.deepEqual(request.resources, [{ kind: 'session', id }]);
      if (request.args) assert.deepEqual(request.args, { request: { sessionId: id, atSeq: requested } });
      return { kind: flags.allow ? 'allow' : 'deny' };
    } },
    workspaceRegistry: { resolveBySession: () => undefined },
    sessionData: {},
    sessionProjections: { getProjections(data: ReadonlyArraySessionData, keys: string[]) {
      calls.push('project');
      assert.ok(data instanceof ReadonlyArraySessionData);
      assert.deepEqual(keys, ['inbox']);
      assert.equal(data.inheritedEventCount, boundary + 1);
      assert.equal(data.seq, boundary + 2);
      const seed = data.snapshotEvents();
      assert.equal(seed.at(-1)?.type, 'session/end-seed');
      assert.deepEqual(seed.slice(0, -1), events.slice(0, boundary + 1));
      const inbox: Record<string, unknown> = { 'next-step': [], 'next-turn': [] };
      const cut = projectionRead({ inbox }, data.seq - 1);
      const meta = cut.meta.inbox!;
      switch (flags.change) {
        case 'identity': flags.current = false; break;
        case 'instance': flags.sameSession = false; break;
        case 'permission': flags.allow = false; break;
        case 'revision': ++source.seq; break;
        case 'storage': view.persistedEventCount = boundary; break;
        case 'failed': meta.error = true; break;
        case 'unregistered': meta.registered = false; break;
        case 'incomplete': meta.seq--; break;
        case 'short': meta.seq--; cut.asOfSeq--; break;
        case 'missing': delete inbox['next-step']; break;
        case 'malformed': inbox['next-turn'] = {}; break;
        case 'throw': throw new Error('projection failed');
        case 'error': return { ...cut, error: 'projection failed' };
      }
      return cut;
    } },
  };
  const ctx = { get: (name: string) => services[name] } as unknown as Context;
  const run = (kind: ForkKind = 'timeline', at = boundary) => {
    requested = at;
    return createAgentFork(
      ctx, { batchDelayMs: 1 }, source as unknown as Session, at, kind,
      () => flags.current, target => stored.push(target),
    );
  };
  return { id, calls, stored, flags, view, source, services, ctx, run };
}

for (const [reason, tail, body, allowed] of [
  ['completed', 'tool', 'before tool', true],
  ['aborted', 'tool', 'before abort', true],
  ['completed', 'later-thinking', 'before thinking', true],
  ['error', 'text', 'partial', true],
  ['max-tokens', 'text', 'partial', true],
  ['interrupted', 'tool', 'before crash', false],
  ['completed', 'thinking', '', false],
  ['completed', 'empty', '', false],
  ['completed', 'text', ' 　 ', false],
  ['completed', 'attempt', 'not final', false],
  ['completed', 'nonappend', 'not appended', false],
] as const) {
  test(`timeline ${reason} ${tail} — live, replay and the inclusive preflight agree`, async () => {
    const log = transcript(reason, body, tail);
    const host = fixture(log);
    const projector = new PresentationProjector();
    const live = log.events.map(e => projector.project(e));
    const replay = new PresentationProjector().fold(log.events);
    assert.deepEqual(live, replay);
    const end = live.at(-1)!;
    assert.equal(end.seq, log.boundary);
    assert.equal((end.payload as { hasFinalAssistantText: boolean }).hasFinalAssistantText,
      reason === 'interrupted' || allowed);
    if (allowed) {
      assert.equal(host.view.persistedEventCount, undefined);
      await host.run();
      assert.deepEqual(host.calls, ['project', 'fork', 'handoff']);
      assert.equal(host.stored.length, 1);
    } else {
      await assert.rejects(host.run(), { message: t(reason === 'interrupted' ? 'fork.interrupted' : 'fork.no_text') });
      assert.deepEqual(host.calls, []);
    }
  });
}

test('real RC2 inbox projection blocks both historical queues on every branch entry', async test => {
  const ctx = await agentLoopContext();
  test.after(() => ctx.fiber.dispose());
  ctx.provide('sessionPersistence', {});
  for (const queue of ['next-turn', 'next-step']) {
    for (const kind of ['timeline', 'fork', 'rewind', 'side'] as const) {
      const log = transcript('completed', 'done', 'tool', queue);
      const host = fixture(log);
      host.services.sessionData = ctx.get('sessionData');
      const parent = new ReadonlyArraySessionData(
        checkSessionLog(host.id, buildSessionHeader(host.id), log.events, undefined, 'snapshot'), ctx.sessionData,
      );
      const live = ctx.sessionProjections.getProjections(parent, ['inbox']);
      assert.deepEqual(live.values.inbox, { 'next-turn': [], 'next-step': [] });
      const reads: unknown[] = [];
      host.services.sessionProjections = {
        getProjections(data: ReadonlyArraySessionData, keys: ['inbox']) {
          const cut = ctx.sessionProjections.getProjections(data, keys);
          reads.push(cut.values.inbox);
          return cut;
        },
      };
      await assert.rejects(host.run(kind), { message: t('fork.pending') });
      assert.equal(reads.length, 1);
      const inbox = reads[0] as Record<string, { id: string }[]>;
      assert.deepEqual(inbox[queue]?.map(m => m.id), ['old']);
      assert.deepEqual(inbox[queue === 'next-step' ? 'next-turn' : 'next-step'], []);
      assert.deepEqual(host.calls, []);
      assert.deepEqual(host.stored, []);
    }
  }
});

for (const change of ['identity', 'instance', 'permission', 'revision', 'storage', 'failed', 'unregistered',
  'incomplete', 'short', 'missing', 'malformed', 'throw', 'error']) {
  test(`fork rejects ${change} during the in-memory projection`, async () => {
    const host = fixture();
    host.flags.change = change;
    await assert.rejects(host.run(), { message: t(
      change === 'identity' || change === 'instance' ? 'fork.stale_identity'
        : change === 'permission' ? 'fork.denied'
        : change === 'revision' || change === 'storage' ? 'fork.stale_revision' : 'fork.pending',
    ) });
    assert.deepEqual(host.calls, ['project']);
    assert.deepEqual(host.stored, []);
  });
}

test('missing access, denied action, missing projection and missing data all prevent writes', async () => {
  for (const name of ['remoteAccess', 'sessionProjections', 'sessionData', 'denied']) {
    const host = fixture();
    assert.ok(canFork(host.ctx, host.id));
    if (name === 'denied') host.flags.allow = false;
    else delete host.services[name];
    const access = name === 'remoteAccess' || name === 'denied';
    assert.equal(canFork(host.ctx, host.id), !access);
    await assert.rejects(host.run(), { message: t(access ? 'fork.denied' : 'fork.pending') });
    assert.deepEqual(host.calls, []);
  }
});

test('unknown parent membership cannot silently produce an unbound fork', async () => {
  const host = fixture();
  delete host.services.workspaceRegistry;
  await assert.rejects(host.run(), { message: t('fork.workspace_changed') });
  assert.deepEqual(host.calls, []);
  assert.deepEqual(host.stored, []);
});

test('a real read-only open repairs a crash in memory and no entry may fork that synthetic tail', async test => {
  const ctx = await agentLoopContext();
  test.after(() => ctx.fiber.dispose());
  const h = fixture();
  const stored = transcript().events.slice(0, 1);
  let closed = 0;
  ctx.provide('sessionPersistence', {
    open: async (id: string, mode: string) => {
      assert.equal(id, h.id);
      assert.equal(mode, 'read');
      return {
        id, header: buildSessionHeader(h.id), inheritedEventCount: 0,
        read: async () => ({ eventState: 'detached', events: stored }),
        close: async () => { ++closed; },
        append: async () => assert.fail('read-only crash repair must not write'),
      };
    },
  });
  const view = await ctx.sessionData.open(h.id, { mode: 'read' });
  const end = view.snapshotEvents().at(-1);
  assert.equal(closed, 1);
  assert.equal(view.persistedEventCount, 1);
  assert.ok(end?.type === 'turn/end' && end.data.reason.kind === 'interrupted');
  Object.assign(h.source, { header: view.header, seq: view.seq, readonlyView: () => view });
  for (const kind of ['timeline', 'fork', 'rewind', 'side'] as const) {
    await assert.rejects(h.run(kind, end.seq), { message: t('fork.stale_boundary') });
  }
  assert.deepEqual(h.calls, []);
  assert.deepEqual(h.stored, []);
});

test('history accepts the last stored end but never a synthetic end, even for explicit rewind', async () => {
  const log = transcript('interrupted');
  const h = fixture(log);
  h.view.persistedEventCount = log.boundary;
  await assert.rejects(h.run('rewind'), { message: t('fork.stale_boundary') });
  await assert.rejects(h.run('timeline'), { message: t('fork.stale_boundary') });
  assert.deepEqual(h.calls, []);
  h.view.persistedEventCount++;
  await h.run('rewind');
  assert.deepEqual(h.calls, ['project', 'fork', 'handoff']);
});

test('an assistant event, an open turn and an out-of-range boundary cannot stand in for turn/end', async () => {
  const log = transcript();
  const host = fixture(log);
  for (const at of [2, log.events.length, log.events.length - 2]) {
    await assert.rejects(host.run('timeline', SessionSeq(at)), { message: t('fork.stale_boundary') });
  }
  assert.deepEqual(host.calls, []);
});

test('commands keep their own selection rules independent of the timeline button', async () => {
  for (const kind of ['fork', 'rewind', 'side'] as const) {
    const h = fixture(transcript('interrupted', '', 'empty'));
    await h.run(kind);
    assert.deepEqual(h.calls, ['project', 'fork', 'handoff']);
  }
});
