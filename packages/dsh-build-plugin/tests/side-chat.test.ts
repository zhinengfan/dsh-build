import { test } from 'node:test';
import assert from 'node:assert/strict';
import { Context, type Logger } from '@deepseek-ai/cordis';
import { testSession } from './helpers/session.js';
import type { Agent } from '@deepseek-ai/dsh-agent';
import { SessionId, SessionSeq, type SessionEvent } from '@deepseek-ai/dsh-session';
import { pickerProjections } from './helpers/resume-picker.js';
import { handleAction } from '../src/index.js';
import { SideChats, sideBoundary } from '../src/runtime/side-chat.js';
import type { RuntimeState } from '../src/runtime/state.js';
import type { PresentationEvent, TuiAction } from '../src/types.js';
import { bindTestWindow, clearTestWindow, windowOf } from './helpers/window.js';
import { AgentTransitionCoordinator } from '../src/runtime/agent-transition.js';
import { claimSubmission, flushSubmissionReceipts } from '../src/runtime/submission-receipt.js';

const prefix: SessionEvent[] = [
  { type: 'turn/start', seq: SessionSeq(0), time: 1, data: { turn: 1 } },
  { type: 'turn/end', seq: SessionSeq(1), time: 2, data: { turn: 1, reason: { kind: 'completed' } } },
];

function withForkHost(ctx: Context, parent: Agent): Context {
  const source = parent.session;
  Object.assign(source.header, { id: parent.id });
  Object.defineProperty(source, 'seq', { get: () => source.snapshotEvents().length });
  const original = source.readonlyView;
  source.readonlyView = () => Object.assign(original(), {
    header: source.header, seq: source.seq, snapshotEvents: source.snapshotEvents,
  });
  const services: Record<string, unknown> = {
    remoteAccess: { decide: () => ({ kind: 'allow' }) },
    sessions: { get: (id: string) => id === source.id ? source : undefined },
    workspaceRegistry: { resolveBySession: () => undefined },
    sessionProjections: pickerProjections, sessionData: {},
  };
  const get = ctx.get.bind(ctx);
  return Object.assign(ctx, { get: (name: string) => get(name) ?? services[name] });
}

test('first send includes standalone events after the last turn/end, up to the next admission', () => {
  const standalone: SessionEvent = { type: 'turn/start', seq: SessionSeq(3), time: 4, data: { turn: 2 } };
  const events: SessionEvent[] = [...prefix,
    { type: 'approval/policy', seq: SessionSeq(2), time: 3, data: { policy: 'ask' } }, standalone];
  assert.equal(sideBoundary(events), 2);
  assert.equal(sideBoundary([prefix[0]!]), undefined);
});

test('a management command before first bind rejects attachments and acknowledges a duplicate once', async () => {
  const id = SessionId('parent');
  const parent = { id, session: { id, header: {}, snapshotEvents: () => [] } } as unknown as Agent;
  const events: PresentationEvent[] = [];
  const ctx = { get(name: string) {
    if (name === 'sessionQuery') return { listSessions: async () => [] };
    if (name === 'commands') return {};
  } } as unknown as Context;
  const state = { deliveredWindow: { sessionId: id, generation: 3 }, tuiReady: true,
    native: { pushEvents(batch: PresentationEvent[]) { events.push(...batch); } },
  } as unknown as RuntimeState;
  bindTestWindow(state, { handle: { agent: parent }, commandBridge: { sideOperation: () => '' } });
  const chats = new SideChats(ctx, { batchDelayMs: 0 }, state, {} as Logger, async () => { throw Error('unexpected child'); });
  assert.throws(() => chats.command(parent, 'hide', false), /用法|Use/);
  const address = { parent: id, generation: 3 };
  const command = { type: 'command-submit', line: '/btw' } as const;
  chats.interact(parent, { ...command, attempt: 1, submissionId: 'with-image', images: [{ mediaType: 'image/png', data: 'AA==' }] }, address);
  await new Promise(resolve => setImmediate(resolve));
  const receipts = () => events.filter(event => event.kind === 'side_receipt')
    .map(event => event.payload as Record<string, unknown>);
  assert.equal(receipts().at(-1)?.receiptKind, 'image-submit-rejected');
  assert.equal(receipts().at(-1)?.accepted, false);
  assert.equal(events.some(event => event.kind === 'side_hide'), false);
  const text = { ...command, attempt: 1, submissionId: 'without-image' };
  chats.interact(parent, text, address);
  chats.interact(parent, text, address);
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(events.filter(event => event.kind === 'side_hide').length, 1);
  const acknowledgements = receipts().filter(receipt => receipt.submissionId === 'without-image');
  assert.equal(acknowledgements.length, 2);
  const ledger = windowOf(state)!.submissions;
  assert.equal(ledger.lookup('with-image')?.result?.acceptance, 'not-accepted');
  assert.equal(ledger.lookup('without-image')?.result?.acceptance, 'accepted');
  assert.ok(acknowledgements.every(receipt => receipt.accepted && receipt.receiptKind === 'submission-receipt'));
});

test('a child survives workspace attach failure, duplicate Enter, and a switch during admission', async () => {
  const id = SessionId('parent');
  const parent = { id, session: { id, header: {}, snapshotEvents: () => prefix,
    readonlyView: () => ({ fork: async (child: string, options: unknown) => {
      assert.deepEqual(options, { at: 1, meta: { origin: 'side', parentSession: id } });
      return { header: { id: child, origin: 'side', parentSession: id } };
    } }),
  } } as unknown as Agent;
  let attachCalls = 0;
  let creates = 0;
  const delivered: string[] = [];
  const events: PresentationEvent[] = [];
  let unblock!: () => void;
  let attaching!: () => void;
  const entered = new Promise<void>(resolve => { attaching = resolve; });
  const gate = new Promise<void>(resolve => { unblock = resolve; });
  const workspace = {
    id: 'selected', sessionIds: [id],
    async attachSession(child: SessionId) {
      if (++attachCalls === 1) throw new Error('attach refused');
      if (attachCalls === 2) { attaching(); await gate; }
      workspace.sessionIds.push(child);
    },
  };
  const agents = { async createFromData({ header: { id: sessionId } }: { header: { id: string } }) {
      creates++;
      return { agent: { id: sessionId, ctx: { get() {}, on() {} },
        session: { id: sessionId, header: { id: sessionId, origin: 'side', parentSession: id }, snapshotEvents: () => [] },
        followup(message: { content: { text: string }[] }) { delivered.push(message.content[0]!.text); },
      } };
  } };
  const ctx = {
    get(name: string) {
      if (name === 'sessionQuery') return { listSessions: async () => [] };
      if (name === 'workspaceRegistry') return { resolveBySession: (key: SessionId) => workspace.sessionIds.includes(key) ? workspace : undefined };
      if (name === 'agents') return agents;
    },
    sessions: { flush: async () => true },
  } as unknown as Context;
  const state = { deliveredWindow: { sessionId: id, generation: 3 }, tuiReady: true,
    native: { pushEvents(batch: PresentationEvent[]) { events.push(...batch); } },
  } as unknown as RuntimeState;
  bindTestWindow(state, { handle: { agent: parent } });
  const childActions: TuiAction[] = [];
  const chats = new SideChats(withForkHost(ctx, parent), { batchDelayMs: 0 }, state, {} as Logger, async handle => {
    const pane = {
      deliveredWindow: { sessionId: handle.agent.id, generation: 2 },
      callbacks: { onAction(action: TuiAction) { childActions.push(action); if (action.type === 'submit') delivered.push(action.text); return true; } },
    } as unknown as RuntimeState;
    bindTestWindow(pane, { session: { id: handle.agent.id, snapshotEvents: () => [
      { type: 'user/message', seq: 4, data: { content: '旁聊' } },
    ] } });
    return pane;
  });
  state.sideChats = chats;
  const send = (submissionId: string, generation = 3) => chats.interact(parent, {
    type: 'submit', attempt: 1, submissionId, text: 'original',
  }, { parent: id, generation });
  chats.open(parent);
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(creates, 0);
  send('first');
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(creates, 1);
  assert.deepEqual(delivered, []);
  assert.match(JSON.stringify(events.at(-1)?.payload), /attach refused/);
  assert.match(JSON.stringify(events.at(-1)?.payload), /session-[a-f0-9-]{36}/);
  assert.equal(events.some(e => e.kind === 'side_update'), false);
  const switching = chats.submitFromMain(parent, { type: 'submit', text: 'direct during switch', submissionId: 'second' });
  await entered;
  state.activeSessionId = 'elsewhere';
  const count = events.length;
  unblock();
  await assert.rejects(switching, /session|会话/i);
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(events.length, count);
  assert.deepEqual(delivered, []);
  state.activeSessionId = id;
  state.deliveredWindow = { sessionId: id, instance: windowOf(state)!.instance, generation: 4 };
  chats.open(parent);
  send('third', 4);
  send('third', 4);
  await new Promise(resolve => setImmediate(resolve));
  assert.deepEqual(delivered, ['original']);
  assert.equal(creates, 1);
  const sent = childActions[0];
  assert.ok(sent?.type === 'submit' && sent.sessionId);
  const { origin } = sent;
  assert.ok(origin && origin.sessionId === sent.sessionId && origin.pane === 'side');
  assert.notEqual(origin.instance, windowOf(state)!.instance);
  assert.equal(events.some(event => event.kind === 'side_receipt' &&
    (event.payload as { submissionId?: string }).submissionId === sent.submissionId), false, 'forwarding is not acceptance');
  const opened = events.filter(event => event.kind === 'side_open').at(-1)!.payload;
  assert.ok(opened && typeof opened === 'object' && 'opening' in opened && typeof opened.opening === 'string');
  const owner = { parent: id, generation: 4, child: sent.sessionId, opening: opened.opening };
  assert.equal(chats.accepts(parent, owner), true);
  assert.equal(chats.accepts(parent, JSON.parse(JSON.stringify({ ...owner, child: null }))), true);
  assert.equal(chats.accepts(parent, { ...owner, opening: 'previous' }), false);
  assert.equal(chats.accepts(parent, { ...owner, generation: 3 }), false);
  assert.equal(chats.accepts(parent, { ...owner, child: 'other' }), false);
  const command: TuiAction = { type: 'command-submit', line: '/model' };
  chats.interact(parent, command, { ...owner, generation: 3 });
  chats.interact(parent, command, { ...owner, child: 'other-child' });
  chats.interact(parent, command, owner);
  await new Promise(resolve => setImmediate(resolve));
  assert.deepEqual(childActions.slice(1), [{ ...command, sessionId: sent.sessionId, origin }]);
  chats.interact(parent, { type: 'command-submit', line: '/copy 1' }, owner);
  chats.interact(parent, { type: 'copy', text: 'reader', requestId: '9' }, owner);
  assert.deepEqual(childActions.slice(-2), [
    { type: 'command-submit', line: '/copy 1', sessionId: sent.sessionId, origin },
    { type: 'copy', text: 'reader', requestId: '9', origin },
  ]);
  for (const generation of [4, 3]) {
    handleAction(ctx, { batchDelayMs: 0 }, state, {} as Logger, {
      type: 'message-quote', requestId: 'side-q', sessionId: sent.sessionId, generation: 2,
      sideWindow: { ...owner, generation }, view: 'side:2', fromSeq: 4, text: '聊', values: { startByte: 3, endByte: 6 },
    });
    const result = events.at(-1);
    assert.equal(result?.kind, 'composer_quote_result');
    const payload = result?.payload;
    assert.ok(payload && typeof payload === 'object' && 'ok' in payload);
    assert.equal(payload.ok, generation === 4);
  }
  assert.deepEqual(delivered, ['original']);

});

test('side delegation reserves the root through child settlement and refuses A after B and child replacement', async () => {
  const id = SessionId('parent');
  const parent = { id, session: { id, header: {}, snapshotEvents: () => prefix,
    readonlyView: () => ({ fork: async (child: string) => ({ id: child, header: { id: child, origin: 'side', parentSession: id } }) }),
  } } as unknown as Agent;
  const events: PresentationEvent[] = [];
  const state = { deliveredWindow: { sessionId: id, generation: 1 }, tuiReady: true,
    native: { pushEvents(batch: PresentationEvent[]) { events.push(...batch); } },
  } as unknown as RuntimeState;
  const root = bindTestWindow(state, { handle: { agent: parent } })!;
  const ctx = {
    get(name: string) {
      if (name === 'sessionQuery') return { listSessions: async () => [] };
      if (name === 'workspaceRegistry') return { resolveBySession: () => undefined };
      if (name === 'agents') return { createFromData: async (session: { id: string }) =>
        ({ agent: { id: session.id, session: { ...session, header: { id: session.id, origin: 'side', parentSession: id } } } }) };
    },
    sessions: { flush: async () => true },
  } as unknown as Context;
  const calls: string[] = [];
  let delayed!: Extract<TuiAction, { type: 'submit' }>;
  const result = (submissionId: string): PresentationEvent => ({
    seq: 0, kind: 'submission-receipt', control: true, payload: { submissionId, acceptance: 'accepted' },
  });
  const pane = { tuiReady: false, callbacks: { onAction(action: TuiAction) {
    if (action.type !== 'submit' && action.type !== 'command-submit') return;
    calls.push(String(action.submissionId));
    if (action.type === 'submit' && action.submissionId === 'A' && action.attempt === 1) delayed = action;
    else claimSubmission(pane, action)!(result(action.submissionId!));
    return true;
  } } } as unknown as RuntimeState;
  const chats = new SideChats(withForkHost(ctx, parent), { batchDelayMs: 0 }, state, {} as Logger, async handle => {
    const { sessionId, instance } = bindTestWindow(pane, { handle })!;
    pane.deliveredWindow = { sessionId, instance, generation: 1 };
    return pane;
  });
  const address = { parent: id, generation: 1 };
  const send = (submissionId: string, attempt = 1) =>
    chats.interact(parent, { type: 'submit', submissionId, attempt, text: 'side' }, address);
  send('A');
  assert.equal(root.submissions.canBegin('A', 2), false);
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(windowOf(pane)!.submissions.canBegin('A', 2), false);
  const finishA = claimSubmission(pane, delayed);
  assert.ok(finishA);
  finishA(result('A'), 'progress');
  send('B');
  send('A', 2);
  await new Promise(resolve => setImmediate(resolve));
  assert.deepEqual(calls, ['A', 'B']);
  assert.equal(root.submissions.canBegin('A', 2), false);
  assert.equal(root.submissions.canBegin('B', 1), false);
  assert.equal(root.submissions.canBegin('B', 2), true);
  assert.partialDeepStrictEqual(events.find(e => e.kind === 'side_receipt')?.payload,
    { submissionId: 'A', attempt: 2, status: 'pending', pendingAttempt: 1 });
  const child = windowOf(pane)!;
  clearTestWindow(pane);
  const replacement = bindTestWindow(pane, { sessionId: child.sessionId })!;
  pane.deliveredWindow = { sessionId: child.sessionId, instance: replacement.instance, generation: 2 };
  finishA(result('A'));
  assert.equal(root.submissions.canBegin('A', 2), true);
  send('A');
  await new Promise(resolve => setImmediate(resolve));
  assert.deepEqual(calls, ['A', 'B']);
  assert.equal(events.at(-1)?.kind, 'side_receipt');
  assert.partialDeepStrictEqual(events.at(-1)?.payload, { submissionId: 'A', attempt: 1, status: 'stale' });
  send('A', 2);
  await new Promise(resolve => setImmediate(resolve));
  assert.deepEqual(calls, ['A', 'B'], 'a later attempt for the original child cannot target its replacement');
  assert.partialDeepStrictEqual(events.at(-1)?.payload,
    { submissionId: 'A', attempt: 2, instance: replacement.instance, accepted: false });
  assert.equal(root.submissions.canBegin('A', 2), false);
  const copy = { type: 'command-submit', submissionId: 'C', attempt: 1, line: '/copy 1' } as const;
  chats.interact(parent, copy, { ...address, child: child.sessionId });
  chats.interact(parent, copy, { ...address, child: child.sessionId });
  assert.deepEqual(calls, ['A', 'B', 'C']);
  assert.equal(root.submissions.canBegin('C', 1), false);
  assert.equal(root.submissions.canBegin('C', 2), true);
});

test('a side handle returned to an expired window is reused without sending the old input', async () => {
  const id = SessionId('parent');
  const state = { deliveredWindow: { sessionId: id, generation: 1 } } as unknown as RuntimeState;
  const parent = { id, session: { id, header: {}, snapshotEvents: () => prefix,
    readonlyView: () => ({ fork: async (child: string) => ({ id: child, header: { id: child, origin: 'side', parentSession: id } }) }),
  } } as unknown as Agent;
  bindTestWindow(state, { handle: { agent: parent } });
  const calls: string[] = [];
  const ctx = {
    get(name: string) {
      if (name === 'sessionQuery') return { listSessions: async () => [] };
      if (name === 'workspaceRegistry') return { resolveBySession: () => undefined };
      if (name === 'agents') return { createFromData: async (session: { id: string }) => {
        calls.push('create');
        state.deliveredWindow = { sessionId: id, instance: windowOf(state)!.instance, generation: 2 };
        return { agent: { id: session.id, session: { ...session, header: { id: session.id, origin: 'side', parentSession: id } } } };
      } };
    },
    sessions: { flush: async () => true },
  } as unknown as Context;
  const chats = new SideChats(withForkHost(ctx, parent), { batchDelayMs: 0 }, state, {} as Logger, async handle => {
    calls.push('bind');
    const pane = { callbacks: { onAction(action: TuiAction) {
      if (action.type === 'submit') calls.push(action.text);
      return true;
    } } } as unknown as RuntimeState;
    const { sessionId, instance } = bindTestWindow(pane, { handle })!;
    pane.deliveredWindow = { sessionId, instance, generation: 1 };
    return pane;
  });
  await assert.rejects(chats.submitFromMain(parent, { type: 'submit', text: 'old', submissionId: 'one' }),
    /expired|失效|过期|变化|切换/i);
  assert.deepEqual(calls, ['create']);
  chats.interact(parent, { type: 'submit', text: 'new', attempt: 1, submissionId: 'two' }, { parent: id, generation: 2 });
  await new Promise(resolve => setImmediate(resolve));
  assert.deepEqual(calls, ['create', 'bind', 'new']);
});

for (const operation of ['close', 'new']) test(`direct sends cannot cross a pending ${operation} decision`, async () => {
  const id = SessionId('parent');
  const parent = { id, session: { id, header: {}, snapshotEvents: () => prefix } } as unknown as Agent;
  const events: PresentationEvent[] = [];
  const state = { deliveredWindow: { sessionId: id, generation: 1 }, tuiReady: true,
    native: { pushEvents(batch: PresentationEvent[]) { events.push(...batch); } },
  } as unknown as RuntimeState;
  bindTestWindow(state, { handle: { agent: parent } });
  const ctx = { get: (name: string) => name === 'sessionQuery' ? { listSessions: async () => [] } : undefined,
  } as unknown as Context;
  const chats = new SideChats(ctx, { batchDelayMs: 0 }, state, {} as Logger, async () => { throw Error('unexpected bind'); });
  chats.open(parent);
  chats.command(parent, operation, false);
  const action = { type: 'submit', text: 'original', submissionId: 'direct' } as const;
  await assert.rejects(chats.submitFromMain(parent, action), /expired|失效|过期|变化|切换/i);
  const decision = events.find(event => event.kind === 'side_decision')?.payload as { id: string };
  assert.ok(decision.id);
  chats.decide(parent, decision.id, 'confirmed');
  await assert.rejects(chats.submitFromMain(parent, action));
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(events.filter(event => event.kind === 'side_closed').length, 1);
});

test('a direct first question keeps the parent boundary from Enter while looking for an existing child', async () => {
  const id = SessionId('parent');
  let events = prefix;
  const parent = { id, session: { id, header: {}, snapshotEvents: () => events,
    readonlyView: () => ({ fork: async (_child: string, options: { at: number }) => {
      end = options.at;
      return { header: { id: _child, origin: 'side', parentSession: id } };
    } }),
  } } as unknown as Agent;
  const state = { deliveredWindow: { sessionId: id, generation: 1 } } as unknown as RuntimeState;
  bindTestWindow(state, { handle: { agent: parent } });
  let end: number | undefined;
  const ctx = {
    get: (name: string) => name === 'sessionQuery' ? { listSessions: async () => [] }
      : name === 'agents' ? { createFromData: async () => { throw new Error('create refused'); } } : undefined,
    sessions: { flush: async () => true },
  } as unknown as Context;
  const chats = new SideChats(withForkHost(ctx, parent), { batchDelayMs: 0 }, state, {} as Logger, async () => { throw Error('unexpected bind'); });
  const sent = chats.submitFromMain(parent, { type: 'submit', text: 'first question', submissionId: 'direct' });
  events = [...prefix, { type: 'turn/start', seq: SessionSeq(2), time: 3, data: { turn: 2 } },
    { type: 'turn/end', seq: SessionSeq(3), time: 4, data: { turn: 2, reason: { kind: 'completed' } } }];
  await assert.rejects(sent, /create refused/);
  assert.equal(end, 1);
});

test('side includes the latest interrupted turn, stopping before the next admission', () => {
  const failed: SessionEvent[] = [
    { type: 'turn/start', seq: SessionSeq(2), time: 3, data: { turn: 2 } },
    { type: 'turn/end', seq: SessionSeq(3), time: 4, data: { turn: 2, reason: { kind: 'interrupted' } } },
  ];
  assert.equal(sideBoundary([...prefix, ...failed]), 3);
  assert.equal(sideBoundary([...prefix, ...failed,
    { type: 'approval/policy', seq: SessionSeq(4), time: 5, data: { policy: 'ask' } },
    { type: 'turn/start', seq: SessionSeq(5), time: 6, data: { turn: 3 } },
  ]), 4);
});

for (const stale of [true, false]) test('side data is closed once by ' + (stale ? 'the expired caller' : 'the rejecting host'), async () => {
  const id = SessionId('parent');
  const state = { deliveredWindow: { sessionId: id, generation: 1 } } as unknown as RuntimeState;
  const calls: string[] = [];
  let saved: string | undefined;
  const data = { close: async () => { calls.push('close'); } };
  const parent = { id, session: { id, header: { agentPreset: 'custom' }, snapshotEvents: () => prefix,
    readonlyView: () => ({ fork: async (_id: string, options: unknown) => {
      saved = _id;
      calls.push('fork');
      assert.deepEqual(options, { at: 1, meta: { origin: 'side', parentSession: id, agentPreset: 'custom' } });
      if (stale) state.deliveredWindow = { sessionId: id, instance: windowOf(state)!.instance, generation: 2 };
      return { ...data, header: { id: _id, origin: 'side', parentSession: id } };
    } }),
  } } as unknown as Agent;
  bindTestWindow(state, { handle: { agent: parent } });
  const ctx = {
    get: (name: string) => name === 'sessionQuery' ? { listSessions: async () => [] }
      : name === 'agents' ? { createFromData: async (owned: typeof data) => {
        calls.push('handoff');
        await owned.close();
        throw new Error('setup refused');
      }, resume: async ({ resumeSessionId }: { resumeSessionId: string }) => {
        calls.push('resume');
        assert.equal(resumeSessionId, saved);
        throw new Error('still unavailable');
      } } : undefined,
    sessions: { flush: async () => true },
  } as unknown as Context;
  const chats = new SideChats(withForkHost(ctx, parent), { batchDelayMs: 0 }, state, {} as Logger, async () => { throw Error('unexpected bind'); });
  await assert.rejects(chats.submitFromMain(parent, { type: 'submit', text: 'first', submissionId: 'direct' }),
    stale ? /expired|stale|失效|过期|变化|切换/i : /setup refused/);
  const expected = stale ? ['fork', 'close'] : ['fork', 'handoff', 'close'];
  assert.deepEqual(calls, expected);
  await assert.rejects(chats.submitFromMain(parent, { type: 'submit', text: 'retry', submissionId: 'again' }),
    (error: Error) => error.message.includes('still unavailable') && error.message.includes(saved!));
  assert.deepEqual(calls, [...expected, 'resume'], 'an empty inventory must not cause a second fork');
});


function sideImageFixture(logger = {} as Logger) {
  const id = SessionId('parent');
  const parent = { id, session: { id, header: {}, snapshotEvents: () => prefix,
    readonlyView: () => ({ fork: async (child: string) => ({ id: child, header: { id: child, origin: 'side', parentSession: id } }) }),
  } } as unknown as Agent;
  const events: PresentationEvent[] = [];
  const commands: TuiAction[] = [];
  const delivered: unknown[] = [];
  const state = { deliveredWindow: { sessionId: id, generation: 2 }, tuiReady: true,
    native: { pushEvents(batch: PresentationEvent[]) { events.push(...batch); } },
  } as unknown as RuntimeState;
  const root = bindTestWindow(state, { handle: { agent: parent } })!;
  const ctx = {
    get(name: string) {
      if (name === 'sessionQuery') return { listSessions: async () => [] };
      if (name === 'workspaceRegistry') return { resolveBySession: () => undefined };
      if (name === 'agents') return { createFromData: async (session: { id: string }) =>
        ({ agent: { id: session.id, session: { ...session, header: { id: session.id, origin: 'side', parentSession: id }, snapshotEvents: () => [] },
          inbox: { nextTurn: [], nextStep: [] }, followup(message: unknown) { delivered.push(message); } } }) };
    },
    sessions: { flush: async () => true },
  } as unknown as Context;
  const pane = {
    sideParent: state,
    transitionCoordinator: new AgentTransitionCoordinator(),
    callbacks: { onAction(action: TuiAction) {
      commands.push(action);
      assert.ok(action.type === 'command-submit');
      claimSubmission(pane, action)!({ seq: 0, kind: 'submission-receipt', control: true,
        payload: { submissionId: action.submissionId!, acceptance: 'accepted' } });
      return true;
    } },
  } as unknown as RuntimeState;
  const chats = new SideChats(withForkHost(ctx, parent), { batchDelayMs: 0 }, state, logger, async handle => {
    const { sessionId, instance } = bindTestWindow(pane, { handle })!;
    pane.deliveredWindow = { sessionId, instance, generation: 1 };
    return pane;
  });
  state.sideChats = chats;
  const send = (submissionId: string, attempt = 1) => {
    const action: Extract<TuiAction, { type: 'submit' }> = { type: 'submit', submissionId, attempt, text: 'B [Image #1]',
      images: [{ data: 'AQ==', mediaType: 'image/png', displayNumber: 1, tokenOrdinal: 0 }],
      ...(attempt > 1 ? { scope: 'text-only' } : {}) };
    return chats.submitFromMain(parent, action, claimSubmission(state, action)!);
  };
  return { parent, id, root, state, pane, chats, events, commands, delivered, send };
}

test('a bound /copy refuses an earlier ID when either ledger is full without retiring the later copy', async () => {
  for (const fillParent of [true, false]) {
    const { id, parent, root, pane, chats, events, commands, send } = sideImageFixture();
    await send('mount');
    const child = windowOf(pane)!;
    const address = { parent: id, generation: 2, child: child.sessionId };
    const copy = (n: number) => chats.interact(parent, {
      type: 'command-submit', line: '/copy 1', submissionId: `cmd-${process.pid}-${n}`, attempt: 1,
    }, address);
    copy(12);
    assert.equal(commands.length, 1);
    const ledger = (fillParent ? root : child).submissions;
    const available = ledger.lookup('mount') ? 510 : 511;
    for (let i = 0; i < available; i++) {
      ledger.begin(`pinned-${i}`, 1).finish!({ acceptance: 'unknown' });
    }
    copy(11);
    assert.equal(commands.length, 1);
    assert.equal(events.at(-1)?.kind, 'side_receipt');
    assert.partialDeepStrictEqual(events.at(-1)?.payload, {
      submissionId: `cmd-${process.pid}-11`, attempt: 1, accepted: false, instance: child.instance,
    });
    assert.equal(ledger.lookup(`cmd-${process.pid}-12`)?.result?.acceptance, 'accepted');
    assert.equal(ledger.begin(`cmd-${process.pid}-11`, 1).reason, 'full');
    assert.deepEqual(root.submissions.unresolved().pending, []);
    assert.deepEqual(child.submissions.unresolved().pending, []);
  }
});

test('a refused child dispatch settles locally and releases the unused child reservation', async () => {
  const { id, root, pane, parent, chats, events, send } = sideImageFixture();
  await send('mount');
  const child = windowOf(pane)!;
  const address = { parent: id, generation: 2, child: child.sessionId };
  let routed: TuiAction | undefined;
  pane.callbacks!.onAction = action => { routed = action; return false; };
  chats.interact(parent, { type: 'command-submit', line: '/copy 1', submissionId: 'copy', attempt: 1,
    origin: { ...address, sessionId: id, instance: root.instance, pane: 'member' } }, address);
  assert.equal(routed?.origin?.pane, 'side');
  assert.equal(child.submissions.lookup('copy'), undefined);
  assert.equal(root.submissions.lookup('copy')?.result?.acceptance, 'not-accepted');
  assert.partialDeepStrictEqual(events.at(-1)?.payload, { submissionId: 'copy', accepted: false, attempt: 1 });
  assert.deepEqual(root.submissions.unresolved().pending, []);
  assert.deepEqual(child.submissions.unresolved().pending, []);
});

test('confirmed side close clears unclaimed work before stopping input and cancelling the agent', async t => {
  const warnings: string[] = [];
  const { parent, root, pane, chats, events, send } = sideImageFixture({
    warn: (message: string) => warnings.push(message),
  } as unknown as Logger);
  await send('mount');
  pane.resumeFrameRead = new AbortController();
  pane.resumeFrameRead.abort = () => { throw new Error('abort failed'); };
  const { handle, submitLane } = windowOf(pane)!;
  await submitLane.whenIdle();
  const calls: string[] = [];
  const nextTurn = [{ id: 'queued', content: [{ type: 'text', text: 'unsent' }] }];
  Object.assign(handle.agent, {
    status: 'running', inbox: { nextTurn, nextStep: [], remove(id: string) {
      calls.push('remove ' + id);
      return nextTurn.pop();
    } },
    cancel() { calls.push('cancel ' + pane.inputStopped); }, whenIdle: async () => {},
  });
  const ctx = new Context();
  t.after(() => ctx.fiber.dispose());
  const session = await testSession(ctx, parent.id);
  Object.assign(parent, { session });
  Object.assign(root, { session });
  Object.assign(handle, { async dispose() { calls.push('dispose'); } });
  chats.command(parent, 'close', false);
  await new Promise(resolve => setImmediate(resolve));
  const decision = events.find(event => event.kind === 'side_decision')?.payload as { id: string };
  assert.ok(decision?.id);
  chats.decide(parent, decision.id, 'confirmed');
  await new Promise(resolve => setImmediate(resolve));
  assert.deepEqual(calls, ['remove queued', 'cancel true', 'dispose']);
  assert.equal(pane.inputStopped, true);
  assert.equal(pane.disposed, true);
  assert.deepEqual([...chats.owned()], []);
  assert.match(warnings.join(' '), /abort failed/);
  assert.ok(!events.some(event => event.kind === 'side_decision_failed'));
  assert.deepEqual(nextTurn, []);
  assert.ok(events.some(event => event.kind === 'side_closed'));
});

test('a bound /btw queued behind image preparation settles only on its retained parent', async () => {
  const { id, root, state, pane, events, delivered, send } = sideImageFixture();
  await send('image');
  const child = windowOf(pane)!;
  await child.submitLane.whenIdle();
  assert.equal(root.submissions.lookup('image')?.result?.canSendText, true);
  let release!: () => void;
  const barrier = new Promise<void>(resolve => { release = resolve; });
  child.submitLane.enqueue(() => true, () => barrier, error => assert.fail(String(error)));
  await send('image', 2);
  const other = bindTestWindow(state, { sessionId: 'other' })!;
  state.deliveredWindow = { sessionId: other.sessionId, instance: other.instance, generation: 3 };
  const n = events.length;
  release();
  await child.submitLane.whenIdle();
  assert.equal(delivered.length, 1);
  assert.equal(events.length, n);
  assert.equal(other.submissions.deferred.size, 0);
  assert.equal(root.submissions.deferred.size, 1);
  state.activeSessionId = id;
  state.deliveredWindow = { sessionId: id, instance: root.instance, generation: 4 };
  flushSubmissionReceipts(state, root);
  flushSubmissionReceipts(state, root);
  assert.equal(events.length, n + 1);
  assert.partialDeepStrictEqual(events.at(-1), {
    kind: 'image-submit-accepted', sessionId: id,
    payload: { submissionId: 'image', attempt: 2, instance: root.instance, recipient: child.sessionId },
  });
});

test('a main image keeps its receipt on main, with retry and model selection bound to the original child', async () => {
  const { parent, id, root, pane, chats, events, commands, delivered, send } = sideImageFixture();
  await send('B');
  await windowOf(pane)!.submitLane.whenIdle();
  const child = windowOf(pane)!;
  assert.equal(delivered.length, 0);
  assert.partialDeepStrictEqual(events.find(e => e.kind === 'image-submit-rejected'), {
    sessionId: id, payload: { instance: root.instance, submissionId: 'B', attempt: 1, recipient: child.sessionId, canSendText: true },
  });
  assert.equal(child.submissions.lookup('B'), undefined);
  const model = { type: 'submission-model', submissionId: 'B', attempt: 1, requestId: 'picker' } as const;
  assert.equal(chats.openRecipientModel(parent, { ...model, attempt: 2 }), false);
  assert.equal(chats.openRecipientModel(parent, model), true);
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(commands.length, 1);
  assert.partialDeepStrictEqual(commands[0], { type: 'command-submit', line: '/model', sessionId: child.sessionId,
    origin: { instance: child.instance, pane: 'side' } });
  await send('B', 2);
  await windowOf(pane)!.submitLane.whenIdle();
  assert.equal(delivered.length, 1);
  assert.partialDeepStrictEqual(delivered[0], { content: [{ type: 'text', text: 'B ' }] });
  assert.partialDeepStrictEqual(events.find(e => e.kind === 'image-submit-accepted'), {
    sessionId: id, payload: { instance: root.instance, submissionId: 'B', attempt: 2, retainedImages: true },
  });
  const retained = { ...model, attempt: 2, requestId: 'retained-picker' };
  assert.equal(chats.openRecipientModel(parent, model), false);
  assert.equal(chats.openRecipientModel(parent, retained), true);
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(commands.length, 2);
  assert.partialDeepStrictEqual(commands[1], { line: '/model', sessionId: child.sessionId });
  await send('C');
  await windowOf(pane)!.submitLane.whenIdle();
  clearTestWindow(pane);
  const next = bindTestWindow(pane, { sessionId: child.sessionId })!;
  pane.deliveredWindow = { sessionId: next.sessionId, instance: next.instance, generation: 2 };
  assert.equal(chats.openRecipientModel(parent, { ...model, submissionId: 'C', requestId: 'picker2' }), false);
  await assert.rejects(send('C', 2), /expired|会话/i);
  assert.equal(commands.length, 2);
  assert.equal(delivered.length, 1);
});


test('before child binding, only the owning opening can cancel preparation of the exact side draft', async () => {
  const id = SessionId('parent');
  const parent = { id, session: { id, header: {}, snapshotEvents: () => prefix } } as unknown as Agent;
  const events: PresentationEvent[] = [];
  const state = { deliveredWindow: { sessionId: id, generation: 1 }, tuiReady: true,
    native: { pushEvents(batch: PresentationEvent[]) { events.push(...batch); } },
  } as unknown as RuntimeState;
  const root = bindTestWindow(state, { handle: { agent: parent } })!;
  let release!: () => void;
  const waiting = new Promise<void>(resolve => { release = resolve; });
  let forks = 0;
  const ctx = {
    get: (name: string) => name === 'sessionQuery' ? { listSessions: async () => { await waiting; return []; } } : undefined,
    sessions: { flush() { forks++; throw Error('must not start a child'); } },
  } as unknown as Context;
  const chats = new SideChats(ctx, { batchDelayMs: 0 }, state, {} as Logger, async () => { throw Error('unexpected pane'); });
  chats.open(parent);
  const { opening } = events[0]!.payload as { opening: string };
  const address = { parent: id, generation: 1, opening };
  const cancel = { type: 'submission-cancel', attempt: 1, submissionId: 'B' } as const;
  chats.interact(parent, { ...cancel, type: 'submit', text: 'B' }, address);
  chats.interact(parent, cancel, { ...address, opening: 'different' });
  chats.interact(parent, { ...cancel, attempt: 2 }, address);
  assert.equal(root.submissions.lookup('B')?.pending, 1);
  chats.interact(parent, cancel, address);
  release();
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(forks, 0);
  assert.equal(root.submissions.hasSettled('B', 1), true);
  const receipt = events.filter(e => e.kind === 'side_receipt').at(-1)!;
  assert.partialDeepStrictEqual(receipt.payload, { submissionId: 'B', attempt: 1, opening, accepted: false });
  assert.match((receipt.payload as { reason: string }).reason, /取消|cancel/i);
});
