import { test, type TestContext } from 'node:test';
import assert from 'node:assert/strict';
import { Context, type Logger } from '@deepseek-ai/cordis';
import { testSession } from './helpers/session.js';
import type { Agent, AgentHandle } from '@deepseek-ai/dsh-agent';
import { SessionId, SessionSeq, type SessionEvent } from '@deepseek-ai/dsh-session';
import { pickerProjections } from './helpers/resume-picker.js';
import { bindSessionRelease } from '../src/runtime/session-release.js';
import { releaseResumeSnapshot } from '../src/runtime/resume-picker-runtime.js';
import { teardown } from '../src/runtime/teardown.js';
import { handleAction } from '../src/index.js';
import { SideChats, sideBoundary } from '../src/runtime/side-chat.js';
import type { RuntimeState } from '../src/runtime/state.js';
import { SIDE_CLOSED_RECORD, type PresentationEvent, type TuiAction } from '../src/types.js';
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
  chats.open(parent);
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
  const publishers: Array<(batch: PresentationEvent[]) => void> = [];
  const chats = new SideChats(withForkHost(ctx, parent), { batchDelayMs: 0 }, state, logger, async (handle, publish, existing) => {
    publishers.push(publish);
    const { sessionId, instance } = bindTestWindow(pane, { handle })!;
    pane.deliveredWindow = { sessionId, instance, generation: 1 };
    if (existing) {
      assert.equal(existing, pane);
      pane.tuiReady = true;
      publish([{ kind: 'user_message', seq: 1, sessionId, payload: { content: 'while detached' } }]);
    }
    return pane;
  });
  state.sideChats = chats;
  const send = (submissionId: string, attempt = 1) => {
    const action: Extract<TuiAction, { type: 'submit' }> = { type: 'submit', submissionId, attempt, text: 'B [Image #1]',
      images: [{ data: 'AQ==', mediaType: 'image/png', displayNumber: 1, tokenOrdinal: 0 }],
      ...(attempt > 1 ? { scope: 'text-only' } : {}) };
    return chats.submitFromMain(parent, action, claimSubmission(state, action)!);
  };
  return { parent, id, root, state, pane, chats, events, commands, delivered, send, ctx, publishers };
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
  let opened = false;
  const ctx = {
    get: (name: string) => name === 'sessionQuery' ? { listSessions: async () => { if (opened) await waiting; return []; } } : undefined,
    sessions: { flush() { forks++; throw Error('must not start a child'); } },
  } as unknown as Context;
  const chats = new SideChats(ctx, { batchDelayMs: 0 }, state, {} as Logger, async () => { throw Error('unexpected pane'); });
  chats.open(parent);
  await new Promise(resolve => setImmediate(resolve));
  opened = true;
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

function barrier() {
  let release!: () => void;
  const wait = new Promise<void>(resolve => { release = resolve; });
  return { wait, release };
}

function heldSide(t: TestContext, pauseCreation = false) {
  const logger = { info() {}, warn() {}, error() {} } as unknown as Logger;
  const h = sideImageFixture(logger);
  const { ctx, state, parent, root, id } = h;
  const bus = new Context();
  Object.assign(state.native!, { dispose() {} });
  bindSessionRelease(bus, state, logger);
  t.after(async () => {
    releaseResumeSnapshot(state);
    await bus.fiber.dispose();
  });
  const calls: string[] = [];
  const entered = barrier();
  const gate = barrier();
  let child!: AgentHandle;
  let conflict = '';
  const original = ctx.get.bind(ctx);
  const agents = original('agents')!;
  const nextTurn = [{ id: 'unsent' }];
  Object.assign(parent, { cancel() { calls.push('stop P'); }, whenIdle: async () => {} });
  Object.assign(root.handle, { dispose: async () => { calls.push('release P'); } });
  const sessions = Object.assign(ctx.sessions, {
    get: (key: string) => key === id ? state.activeSessionId === id ? windowOf(state)!.session : parent.session
      : key === child?.agent.id ? child.agent.session : undefined,
    list: () => child ? [child.agent.session] : [],
  });
  Object.assign(state, { sessions, transitionCoordinator: new AgentTransitionCoordinator() });
  const service = {
    async createFromData(...args: Parameters<typeof agents.createFromData>) {
      calls.push('create');
      child = await agents.createFromData(...args);
      Object.assign(child.agent, {
        status: 'running', inbox: { nextTurn, nextStep: [] },
        cancel() { calls.push('stop C'); }, whenIdle: async () => {},
      });
      Object.assign(child, { dispose: async () => { calls.push('release C'); } });
      entered.release();
      if (pauseCreation) await gate.wait;
      return child;
    },
    get: (key: string) => key === child?.agent.id ? conflict === 'writer' ? parent : child.agent : undefined,
    resume: () => { calls.push('resume'); throw new Error('second writer'); },
  };
  Object.assign(ctx, { get(name: string) {
    if (name === 'sessions') return sessions;
    if (name === 'agents') return service;
    if (name === 'workspaceRegistry') return {
      archivedSessionIds: conflict === 'unknown' ? undefined : conflict === 'archived' ? [child.agent.id] : [],
      resolveBySession: () => undefined,
    };
    if (name === 'sessionQuery') return { async listSessions() {
      if (!child || conflict === 'missing') return [];
      const header = child.agent.session.header;
      const row = { header, live: true };
      if (conflict === 'duplicate') return [row, { header: { ...header, id: 'other' }, live: false }];
      return [row];
    } };
    return original(name);
  } });
  const reopen = () => {
    const fresh = { ...parent, session: { ...parent.session, header: { ...parent.session.header, id } } } as Agent;
    Object.assign(fresh.session, { snapshotEvents() {
      if (conflict !== 'closed' && conflict !== 'malformed') return prefix;
      const data = { child: conflict === 'closed' ? child.agent.id : 1 };
      return [...prefix, { type: SIDE_CLOSED_RECORD, ignorable: true, data }];
    } });
    const entry = bindTestWindow(state, { handle: { agent: fresh } })!;
    state.deliveredWindow = { sessionId: id, instance: entry.instance, generation: 5 };
    delete state.releasedWindow;
    return fresh;
  };
  const stop = (...sessionIds: string[]) => bus.parallel('workspace/session-stop', { sessionIds: sessionIds.map(key => SessionId(key)) });
  return { ...h, calls, entered, gate, child: () => child, nextTurn, reopen, stop, logger, bus, conflict: (value: string) => { conflict = value; } };
}

test('stopping a parent detaches only its observer and a fresh opening recovers the same writer', async t => {
  const h = heldSide(t);
  await h.send('start');
  const [owner] = [...h.chats.owned()];
  const handle = h.child();
  const address = { parent: h.id, opening: owner!.opening, child: handle.agent.id, generation: 2 };
  await h.stop(h.id);
  assert.deepEqual(h.calls, ['create', 'stop P', 'release P']);
  assert.equal(h.chats.accepts(h.parent, address), false);
  assert.ok(h.events.some(event => event.kind === 'session_released' && JSON.stringify(event.payload).includes('/btw')));
  const fresh = h.reopen();
  await assert.rejects(h.chats.submitFromMain(fresh, { type: 'submit', text: 'preserve' }), /btw/);
  for (const reason of ['writer', 'duplicate', 'missing', 'archived', 'unknown', 'closed', 'malformed']) {
    h.conflict(reason);
    h.chats.open(fresh);
    await new Promise(resolve => setImmediate(resolve));
    assert.equal(h.events.at(-1)?.kind, 'command_result');
    assert.equal(windowOf(h.state)?.handle.agent, fresh);
    assert.equal(h.publishers.length, 1);
  }
  h.conflict('');
  const previous = { ...handle };
  h.state.releases!.set(previous, Promise.resolve());
  h.chats.open(fresh);
  await assert.rejects(h.chats.submitFromMain(fresh, { type: 'submit', text: 'keep' }), /释放|released/);
  assert.equal(h.publishers.length, 1);
  h.state.releases!.delete(previous);
  h.chats.open(fresh);
  await new Promise(resolve => setImmediate(resolve));
  const [next] = [...h.chats.owned()];
  assert.equal(next?.handle, handle);
  assert.notEqual(next?.opening, address.opening);
  assert.equal(h.chats.accepts(fresh, { ...address, generation: 5 }), false);
  assert.equal(h.chats.accepts(fresh, { ...address, generation: 5, opening: next!.opening }), true);
  assert.match(JSON.stringify(h.events.at(-1)?.payload), /while detached/);
  const count = h.events.length;
  h.publishers[0]!([{ kind: 'submission-receipt', seq: 2, payload: { submissionId: 'old' } }]);
  h.chats.interact(h.parent, { type: 'cancel' }, address);
  assert.equal(h.events.length, count);
  assert.deepEqual(h.commands, []);
  assert.deepEqual(h.delivered, []);
  assert.deepEqual(h.nextTurn, [{ id: 'unsent' }]);
  assert.deepEqual(h.calls, ['create', 'stop P', 'release P']);
  await h.stop(handle.agent.id);
  assert.deepEqual(h.calls.slice(3), ['stop C', 'release C']);
});

for (const together of [false, true]) {
  test(together ? 'a group stop joins a child still being created' : 'a late child is retained without replaying the interrupted send', async t => {
    const h = heldSide(t, true);
    const first = assert.rejects(h.send('start'));
    await h.entered.wait;
    const stopped = h.stop(h.id, ...(together ? [h.child().agent.id] : []));
    if (!together) {
      await stopped;
      const parent = h.reopen();
      h.chats.open(parent);
      assert.equal(h.events.at(-1)?.kind, 'command_result');
    }
    h.gate.release();
    await Promise.all([first, stopped]);
    if (!together) {
      h.chats.open(windowOf(h.state)!.handle.agent);
      await new Promise(resolve => setImmediate(resolve));
      assert.equal(h.publishers.length, 1);
      assert.equal(windowOf(h.pane)?.handle, h.child());
      await h.stop(h.child().agent.id);
    }
    assert.deepEqual(h.delivered, []);
    assert.deepEqual(h.calls.slice().sort(), ['create', 'release C', 'release P', 'stop C', 'stop P']);
  });
}

test('a previously detached side still names its parent when another released window is visible', async t => {
  const h = heldSide(t);
  await h.send('start');
  await h.stop(h.id);
  h.reopen();
  Object.assign(windowOf(h.state)!.handle, { dispose: async () => { h.calls.push('release P'); } });
  h.state.activeSessionId = null;
  const visible = { sessionId: 'visible', instance: 'read-only', generation: 6 };
  h.state.deliveredWindow = visible;
  h.state.releasedWindow = { ...visible, deleted: false };
  const before = h.events.length;
  await h.stop(h.id);
  assert.ok(h.events.slice(before).some(event => event.sessionId === 'visible' && event.kind === 'command_result'
    && JSON.stringify(event.payload).includes('/btw') && JSON.stringify(event.payload).includes(h.id)));
  assert.deepEqual(h.calls, ['create', 'stop P', 'release P', 'stop P', 'release P']);
  await h.stop(h.child().agent.id);
  assert.deepEqual(h.calls.slice(-2), ['stop C', 'release C']);
});

for (const exit of ['delete', 'exit', 'group', 'background']) {
  test('a retained side writer is released once on ' + exit, async t => {
    const h = heldSide(t);
    await h.send('start');
    const child = h.child().agent.id;
    if (exit === 'background') {
      const other = bindTestWindow(h.state, { sessionId: 'visible' })!;
      h.state.deliveredWindow = { sessionId: 'visible', instance: other.instance, generation: 3 };
    }
    await h.stop(h.id, ...(exit === 'group' ? [child] : []));
    if (exit === 'background') {
      assert.ok(h.events.some(event => event.sessionId === 'visible' && event.kind === 'command_result'
        && JSON.stringify(event.payload).includes('/btw') && JSON.stringify(event.payload).includes(h.id)));
    }
    if (exit === 'exit') await teardown(h.state, { kind: 'user' }, h.logger);
    else {
      await Promise.all([h.stop(h.id, child), h.stop(child)]);
      await h.bus.parallel('workspace/session-deleted', { sessionIds: [h.id, child] });
    }
    assert.deepEqual([...h.chats.owned()], []);
    assert.deepEqual(h.calls.slice().sort(), ['create', 'release C', 'release P', 'stop C', 'stop P']);
  });
}

test('a close prompt blocks the current drawer but cannot reserve the next window', async t => {
  const h = heldSide(t);
  await h.send('start');
  h.chats.command(h.parent, 'close', false);
  await new Promise(resolve => setImmediate(resolve));
  const old = h.events.find(event => event.kind === 'side_decision')?.payload as { id: string; opening: string };
  assert.ok(old?.id);
  h.chats.open(h.parent);
  assert.equal(h.events.at(-1)?.kind, 'command_result');
  await assert.rejects(h.chats.submitFromMain(h.parent, { type: 'submit', text: 'keep' }), /关闭|closing/);
  h.state.deliveredWindow = { sessionId: h.id, instance: h.root.instance, generation: 3 };
  h.chats.open(h.parent);
  await new Promise(resolve => setImmediate(resolve));
  h.chats.decide(h.parent, old.id, 'confirmed');
  h.chats.interact(h.parent, { type: 'command-submit', line: '/copy 1', attempt: 1, submissionId: 'fresh' },
    { parent: h.id, generation: 3, child: h.child().agent.id, opening: old.opening });
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(h.commands.length, 1);
  assert.deepEqual(h.calls, ['create']);
  await h.stop(h.id, h.child().agent.id);
});

for (const failure of ['throw', 'false', 'before']) {
  test('side close distinguishes an unconfirmed record from pre-append failure: ' + failure, async t => {
    const h = heldSide(t);
    await h.send('start');
    const session = await testSession(h.bus, h.id);
    Object.assign(h.parent, { session });
    Object.assign(h.root, { session });
    const gate = barrier();
    const entered = barrier();
    Object.assign(h.ctx.sessions, { async flush(value: Agent['session']) {
      if (value !== session) return failure !== 'before';
      entered.release();
      await gate.wait;
      if (failure === 'throw') throw new Error('host flush failed');
      return false;
    } });
    h.chats.command(h.parent, 'close', false);
    await new Promise(resolve => setImmediate(resolve));
    const id = (h.events.find(event => event.kind === 'side_decision')?.payload as { id: string }).id;
    h.chats.decide(h.parent, id, 'confirmed');
    if (failure !== 'before') {
      await entered.wait;
      const [owner] = [...h.chats.owned()];
      h.chats.interact(h.parent, { type: 'submit', submissionId: 'during', text: 'keep', attempt: 1 },
        { parent: h.id, child: h.child().agent.id, opening: owner!.opening, generation: 2 });
      assert.equal(h.root.submissions.hasSettled('during', 1), true);
      assert.partialDeepStrictEqual(h.events.at(-1)?.payload, { submissionId: 'during', accepted: false });
      h.state.activeSessionId = null;
      gate.release();
    }
    await new Promise(resolve => setImmediate(resolve));
    assert.equal(!!h.pane.inputStopped, failure !== 'before');
    assert.equal(h.events.some(event => event.kind === 'side_closed'), false);
    assert.equal(h.calls.includes('release C'), false);
    assert.equal(session.snapshotEvents().length > 0, failure !== 'before');
    assert.deepEqual(h.commands, []);
  });
}

test('exit joining a confirmed close does not dispose the same writer twice', async t => {
  const h = heldSide(t);
  await h.send('start');
  const session = await testSession(h.bus, h.id);
  Object.assign(h.parent, { session });
  Object.assign(h.root, { session });
  const entered = barrier();
  const gate = barrier();
  Object.assign(h.ctx.sessions, { async flush(value: Agent['session']) {
    if (value === session) {
      entered.release();
      await gate.wait;
    }
    return true;
  } });
  h.chats.command(h.parent, 'close', false);
  await new Promise(resolve => setImmediate(resolve));
  const id = (h.events.find(event => event.kind === 'side_decision')?.payload as { id: string }).id;
  h.chats.decide(h.parent, id, 'confirmed');
  await entered.wait;
  const handles = new Set<AgentHandle>();
  const draining = h.chats.stopForExit({ kind: 'user' }, handles);
  gate.release();
  await draining;
  assert.ok(!handles.has(h.child()));
  assert.deepEqual(h.calls, ['create', 'stop C', 'release C']);
});
