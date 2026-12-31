import { test, type TestContext } from 'node:test';
import assert from 'node:assert/strict';
import { Context } from '@deepseek-ai/cordis';
import { agentEvents, emitAgentEvent, type Agent } from '@deepseek-ai/dsh-agent';
import { createToolResultMessage, createUserMessage, ToolCallId, type UserMessage } from '@deepseek-ai/dsh-llm';
import SessionProjectionRegistry from '@deepseek-ai/dsh-session-projection';
import PlanModeController, { EXIT_PLAN_MODE } from '@deepseek-ai/dsh-plan-mode';
import type { AgentToolRegistry, ToolRunContext } from '@deepseek-ai/dsh-tools';
import ApprovalService from '@deepseek-ai/dsh-user-approval';
import UserQuestionService, { UserQuestionError, type AskUserQuestionItem } from '@deepseek-ai/dsh-user-questions';
import { ApprovalAnswerer } from '../src/approval.js';
import { QuestionBridge, questionToDto } from '../src/questions.js';
import type { PresentationEvent, RequestBinding } from '../src/types.js';
import { testSession } from './helpers/session.js';

const owner = { sessionId: 'interaction', instance: 'live-instance' };
const origin = { ...owner, generation: 2, pane: 'main' as const };
const callId = ToolCallId('timed-question');
const questions = [{ id: 'scope', question: '选择范围', options: [{ label: '本次' }] }];
const answers = [{ id: 'scope', selected: ['本次'] }];

function identity(event: PresentationEvent) {
  const { instance, requestId, revision, callId } = event.payload as Pick<RequestBinding, 'instance' | 'requestId' | 'revision' | 'callId'>;
  assert.equal(instance, owner.instance);
  assert.equal(event.sessionId, owner.sessionId);
  assert.equal(event.control, true);
  return { requestId, revision, approvalKey: callId, origin };
}

async function harness(t: TestContext) {
  const ctx = new Context();
  t.after(() => ctx.fiber.dispose());
  const session = await testSession(ctx, owner.sessionId);
  await ctx.plugin(SessionProjectionRegistry);
  const inbox: UserMessage[] = [];
  const agent = {
    id: session.id, ctx, session, status: 'running', inbox: { nextTurn: [], nextStep: inbox },
    steer(message: UserMessage) {
      inbox.push(message);
      emitAgentEvent(ctx, agent, 'agent/inbox/inserted', { message });
    },
  } as unknown as Agent;
  ctx.provide('agents', { list: () => [agent], get: (id: string) => id === agent.id ? agent : undefined });
  await ctx.plugin(UserQuestionService);
  await ctx.plugin(ApprovalService);
  const events: PresentationEvent[] = [];
  const push = (event: PresentationEvent) => events.push(event);
  const approvals = new ApprovalAnswerer(owner, push);
  const bridge = new QuestionBridge(owner, agent, push);
  const off = bridge.install();
  const uninstall = approvals.install(agent);
  t.after(() => { uninstall(); approvals.clear(); off(); });
  ctx.on('session/event', (source, event) => {
    if (source === session) bridge.onEvent(event);
  });
  const card = () => events.filter(e => e.kind === 'question').at(-1)!;
  const phase = () => (card().payload as { phase: string }).phase;
  const answer = (event = card()) => ({ type: 'question-answer' as const, ...identity(event), answers });
  const logged = () => {
    session.append('turn/start', { turn: 1 });
    session.append('step/start', { turn: 1, step: 1 });
    session.append('request/header', {
      header: { config: { provider: 'fixture', model: 'fixture' }, tools: [{
        name: 'ask_user_question', description: 'Ask',
        parameters: { type: 'object', properties: { timeout: { type: 'integer' } } },
      }] }, reason: 'initial',
    });
    session.append('tool/call', {
      turn: 1, step: 1, callId, name: 'ask_user_question', arguments: JSON.stringify({ questions }),
    });
  };
  const continued = () => session.append('tool/result', {
    turn: 1, step: 1, message: createToolResultMessage({
      callId, content: [{ type: 'text', text: JSON.stringify({ pending: true, callId }) }], isError: false,
    }),
  }, { surfaceOp: 'append' });
  return { ctx, agent, session, events, approvals, bridge, inbox, off, card, answer, phase, logged, continued };
}

test('ten same-name approvals settle only their nonces in arbitrary order, with absent and repeated call IDs', async t => {
  const { ctx, agent, session, events, approvals } = await harness(t);
  session.append('turn/start', { turn: 1 });
  const signals = Array.from({ length: 10 }, () => new AbortController());
  const order = [7, 2, 9, 4, 0, 8, 1, 5, 3, 6];
  const promises = new Map(order.map(i => [i, ctx.approval.request({
    agent, toolName: 'bash', reason: 'command-' + i, signal: signals[i]!.signal,
    ...(i % 3 ? { callId: ToolCallId(i % 2 ? 'repeated' : 'call-' + i) } : {}),
  })]));
  await new Promise<void>(resolve => setImmediate(resolve));
  assert.equal(new Set(approvals.pendingKeys()).size, 10);
  const audits = session.snapshotEvents().filter(event => event.type === 'approval/asked');
  assert.equal(audits.length, 10);
  const cards = events.filter(e => e.kind === 'approval_request');
  assert.equal(cards.length, 10);
  const ids = new Set(cards.map(card => identity(card).requestId));
  assert.ok(audits.every(event => !ids.has(event.data.id)));
  let left = 10;
  for (const i of [6, 1, 7, 3, 5, 2, 4, 8, 0, 9]) {
    const event = cards.find(e => (e.payload as { reason: string }).reason === 'command-' + i)!;
    const action = { ...identity(event), type: i % 2 ? 'approve' as const : 'deny' as const };
    assert.equal(approvals.decide({ ...action, revision: action.revision + 1 }), false);
    assert.equal(approvals.decide({ ...action, origin: { ...origin, instance: 'other' } }), false);
    assert.equal(approvals.decide({ ...action, approvalKey: 'bash' }), false);
    if (i === 3) signals[i]!.abort();
    else assert.equal(approvals.decide(action), true);
    assert.equal(approvals.decide(action), false);
    assert.equal(await promises.get(i), i === 3 ? 'cancelled' : i % 2 ? 'allowed-once' : 'rejected');
    assert.equal(approvals.pendingCount(), --left);
    assert.equal(identity(events.at(-1)!).requestId, action.requestId);
  }
  assert.equal(session.snapshotEvents().filter(event => event.type === 'approval/decided').length, 10);
});

test('localized approval prompts stay on the live request and the original audit reason stays intact', async t => {
  const { ctx, agent, session, approvals, events } = await harness(t);
  session.append('turn/start', { turn: 1 });
  const displayReason = { en: 'Run in /tmp/team', zh: '在 /tmp/team 执行' };
  const pending = ctx.approval.request({ agent, toolName: 'bash', reason: 'audit', displayReason });
  await new Promise<void>(resolve => setImmediate(resolve));
  const card = events.find(event => event.kind === 'approval_request')!;
  assert.deepEqual((card.payload as { displayReason: unknown }).displayReason, displayReason);
  const audit = session.snapshotEvents().find(event => event.type === 'approval/asked')!;
  assert.equal(audit.data.reason, 'audit');
  assert.ok(!('displayReason' in audit.data));
  assert.equal(approvals.decide({ ...identity(card), type: 'deny' }), true);
  assert.equal(await pending, 'rejected');
});

test('foreign agents including other handles with the same id and unscoped requests fall through', async t => {
  const { ctx, agent, events } = await harness(t);
  const other = { ...agent };
  assert.equal(await ctx.waterfall('approval/request', { agent: other, toolName: 'read' },
    async () => 'rejected' as const), 'rejected');
  for (const target of [undefined, other]) {
    assert.deepEqual(await ctx.waterfall('user-questions/request', { questions, agent: target },
      async () => ({ answers })), { answers });
  }
  assert.equal(events.length, 0);
});

test('blocking questions submit one complete batch by id, option order and original custom text', async t => {
  const { ctx, agent, bridge, answer } = await harness(t);
  const promise = ctx.userQuestions.ask({ agent, questions: [
    { id: 'detail', question: '补充' },
    { ...questions[0]!, multiSelect: true },
  ] });
  const detail = { id: 'detail', selected: [], custom: ' 保留原样 ' };
  const selected = { ...answers[0]!, custom: '补充' };
  assert.equal(bridge.respond(answer()), false);
  assert.equal(bridge.respond({ ...answer(), answers: [detail, detail] }), false);
  assert.equal(bridge.respond({ ...answer(), answers: [detail, { id: 'scope', selected: ['fake'] }] }), false);
  const action = { ...answer(), answers: [selected, detail] };
  assert.equal(bridge.respond(action), true);
  assert.equal(bridge.respond(action), false);
  assert.deepEqual(await promise, { answers: [selected, detail] });
});

test('approval intent accepts only the original fixed labels, including remember when offered', async t => {
  const { ctx, agent, bridge, card, answer } = await harness(t);
  for (const remember of [undefined, { approve: 'persist:grant', reject: 'persist:deny' }]) {
    const labels = ['grant', 'deny', ...(remember ? Object.values(remember) : [])];
    for (const label of labels) {
      const item: AskUserQuestionItem = {
        ...questions[0]!, detail: 'scope', options: [...labels].reverse().map(label => ({ label })),
        intent: { kind: 'approval', approve: 'grant', reject: 'deny', ...(remember ? { remember } : {}) },
      };
      const pending = ctx.userQuestions.ask({ agent, questions: [item] });
      assert.deepEqual((card().payload as { questions: unknown[] }).questions, [item]);
      for (const response of [{ selected: [] }, { selected: [label], custom: 'more' }, { selected: ['always'] }]) {
        assert.equal(bridge.respond({ ...answer(), answers: [{ id: 'scope', ...response }] }), false);
      }
      const batch = [{ id: 'scope', selected: [label] }];
      assert.equal(bridge.respond({ ...answer(), answers: batch }), true);
      assert.deepEqual(await pending, { answers: batch });
    }
  }
});

test('ask(timeoutMs) observes the real host clock without holding it and cannot answer after expiry', async t => {
  const { ctx, agent, bridge, events, answer } = await harness(t);
  const pending = ctx.userQuestions.ask({ agent, questions, timeoutMs: 50 });
  const action = answer();
  await assert.rejects(pending, { code: 'ASK_TIMED_OUT' });
  const tick = events.find(event => typeof (event.payload as { expiresAt?: number }).expiresAt === 'number');
  assert.partialDeepStrictEqual(tick?.payload, { phase: 'blocking' });
  assert.equal((events.at(-1)!.payload as { outcome: string }).outcome, 'expired');
  assert.equal(bridge.respond(action), false);
  assert.equal(bridge.repushPending(), 0);
});

test('askTimed expires without a client hold, only a continued projection authorizes a new answer', async t => {
  const { ctx, agent, session, bridge, events, card, phase, answer, inbox, logged, continued } = await harness(t);
  logged();
  const pending = ctx.userQuestions.askTimed({ agent, questions }, callId, 35);
  const foreground = answer();
  assert.equal(phase(), 'timed');
  assert.deepEqual(await pending, { pending: true, callId });
  assert.equal(bridge.respond(foreground), false);
  bridge.repushPending();
  assert.equal(phase(), 'open');
  assert.equal(bridge.respond(answer()), false);
  continued();
  assert.equal(phase(), 'continued');
  assert.notEqual(identity(card()).requestId, foreground.requestId);
  assert.equal(bridge.respond(foreground), false);
  const running = answer();
  Object.assign(agent, { status: 'idle' });
  assert.equal(bridge.respond(running), false, 'idle transition requires a new wake warning');
  assert.equal((card().payload as { mayWake: boolean }).mayWake, true);
  const late = answer();
  assert.equal(bridge.respond(late), true);
  assert.equal(bridge.respond(late), false);
  assert.equal(phase(), 'queued');
  assert.equal(inbox.length, 1);
  const reply = inbox.shift()!;
  assert.deepEqual(reply.source, { kind: 'user-question-reply', callId, outcome: 'answered' });
  emitAgentEvent(ctx, agent, 'agent/inbox/claimed', { message: reply, turn: 1 });
  assert.equal(phase(), 'claimed');
  session.append('user/message', reply, { surfaceOp: 'append' });
  assert.equal(events.at(-1)!.kind, 'question_settled');
  assert.equal(bridge.repushPending(), 0);
});

test('resume repair authorizes only the original projected question, never an untracked tool result', async t => {
  const { session, bridge, phase, card, answer, logged, events, inbox } = await harness(t);
  logged();
  const interrupted = (id: ToolCallId) => session.append('tool/result', {
    turn: 1, step: 1, message: createToolResultMessage({
      callId: id, content: [{ type: 'text', text: 'interrupted' }], isError: true,
    }), error: { name: 'ToolOutcomeUnknownError', code: 'TOOL_OUTCOME_UNKNOWN' },
  }, { surfaceOp: 'append' });
  const original = answer();
  assert.equal(phase(), 'open');
  assert.equal(bridge.respond(original), false);
  const before = events.length;
  interrupted(ToolCallId('unrelated'));
  assert.equal(events.length, before);
  interrupted(callId);
  assert.equal(phase(), 'continued');
  assert.equal(identity(card()).approvalKey, callId);
  assert.equal(bridge.respond(original), false);
  assert.equal(bridge.respond(answer()), true);
  assert.equal(inbox.length, 1);
});

test('a PTC question becomes answerable only on a successful pending dispatch under its sub-call', async t => {
  const { session, bridge, phase, card, answer, events, inbox } = await harness(t);
  session.append('turn/start', { turn: 1 });
  session.append('step/start', { turn: 1, step: 1 });
  const parent = ToolCallId('root');
  const sub = ToolCallId('root:ptc:2');
  // The PTC plugin contributes this optional Session event only in its preset.
  const ptc = session as typeof session & { append(type: 'tool/ptc-dispatch', data: unknown): void };
  const dispatch = (subCallId: ToolCallId, isError: boolean) => ptc.append('tool/ptc-dispatch', {
    rootCallId: parent, parentCallId: parent, subCallId, name: 'ask_user_question', isError,
    arguments: { questions }, content: [{ type: 'text', text: JSON.stringify({ pending: true, callId: subCallId }) }],
  });
  dispatch(ToolCallId('root:ptc:1'), true);
  assert.equal(events.length, 0);
  dispatch(sub, false);
  assert.equal(phase(), 'continued');
  assert.equal(identity(card()).approvalKey, sub);
  assert.equal(bridge.respond({ ...answer(), approvalKey: parent }), false);
  assert.equal(bridge.respond(answer()), true);
  assert.deepEqual(inbox[0]!.source, { kind: 'user-question-reply', callId: sub, outcome: 'answered' });
});

test('synchronous discard during steer cannot be overwritten by the returning answer call', async t => {
  const { ctx, agent, bridge, phase, answer, logged, continued } = await harness(t);
  logged();
  continued();
  const original = answer();
  let attempts = 0;
  Object.assign(agent, { steer(message: UserMessage) {
    attempts++;
    const nested = bridge.respond(original);
    assert.equal(nested, false);
    emitAgentEvent(ctx, agent, 'agent/inbox/inserted', { message });
    emitAgentEvent(ctx, agent, 'agent/inbox/discarded', { message });
  } });
  assert.equal(bridge.respond(original), true);
  assert.equal(attempts, 1);
  assert.equal(phase(), 'continued');
  assert.equal(bridge.respond(original), false);
  assert.equal(bridge.respond(answer()), true);
  assert.equal(attempts, 2);
});

test('only a matching discarded message and current continued projection unlock a queued reply', async t => {
  const { ctx, agent, bridge, inbox, phase, answer, logged, continued } = await harness(t);
  logged();
  continued();
  const original = answer();
  assert.equal(bridge.respond(original), true);
  const message = inbox.shift()!;
  for (const wrong of [
    { ...message, id: createUserMessage({ source: { kind: 'user' }, content: [] }).id },
    { ...message, source: { kind: 'user' as const } },
    { ...message, source: { ...message.source, callId: ToolCallId('other') } },
  ]) emitAgentEvent(ctx, agent, 'agent/inbox/discarded', { message: wrong });
  emitAgentEvent(ctx, { ...agent }, 'agent/inbox/discarded', { message });
  bridge.repushPending();
  assert.equal(phase(), 'queued');
  assert.equal(bridge.respond(answer()), false);
  emitAgentEvent(ctx, agent, 'agent/inbox/discarded', { message });
  assert.equal(phase(), 'continued');
  assert.equal(bridge.respond(original), false);
  assert.equal(bridge.respond(answer()), true);
  assert.equal(inbox.length, 1);
});

test('REPLY_QUEUED without a known message remains locked across spurious discards and rebinds', async t => {
  const { ctx, agent, bridge, inbox, phase, answer, logged, continued } = await harness(t);
  logged();
  continued();
  assert.equal(ctx.userQuestions.answer(agent, callId, { answers }), true);
  const message = inbox.shift()!;
  bridge.clear();
  bridge.repushPending();
  assert.equal(bridge.respond(answer()), true);
  assert.equal(phase(), 'queued');
  emitAgentEvent(ctx, agent, 'agent/inbox/discarded', { message });
  bridge.repushPending();
  assert.equal(phase(), 'queued');
  assert.equal(bridge.respond(answer()), false);
  assert.equal(inbox.length, 0);
});

test('teardown and interruption reject pending questions without inventing a submitted answer', async t => {
  const { ctx, agent, bridge, off, answer } = await harness(t);
  const controller = new AbortController();
  const pending = ctx.userQuestions.ask({ agent, questions, signal: controller.signal });
  const reason = new UserQuestionError('interrupted', 'ASK_ABORTED');
  controller.abort(reason);
  await assert.rejects(pending, error => error === reason);
  const timed = ctx.userQuestions.askTimed({ agent, questions }, callId, 5000);
  const action = answer();
  off();
  await assert.rejects(timed, { code: 'ASK_ABORTED' });
  assert.equal(bridge.respond(action), false);
  assert.equal(bridge.pendingCount(), 0);
});

test('a live review remains a single request when its call is also in the question projection', async t => {
  const { ctx, agent, bridge, card, logged } = await harness(t);
  logged();
  const pending = ctx.userQuestions.ask({ agent, questions: [{
    id: 'review', question: 'Review?', detail: '# Plan',
    options: [{ label: 'Revise' }, { label: 'Go' }],
    intent: { kind: 'plan-review', approve: 'Go', callId },
  }] });
  assert.equal(bridge.repushPending(), 1);
  assert.equal(bridge.respond({ ...identity(card()), ...owner, generation: 2, type: 'plan-review-decision', value: 'approve' }), true);
  assert.deepEqual(await pending, { answers: [{ id: 'review', selected: ['Go'] }] });
});

test('a new plan revokes the old callback and stale decisions never approve it', async t => {
  const { ctx, agent, bridge, card, events } = await harness(t);
  const plan = (n: number) => ctx.userQuestions.ask({ agent, questions: [{
    id: 'review', question: 'Review?', detail: '# Plan ' + n,
    options: [{ label: 'Revise' }, { label: 'Go' }],
    intent: { kind: 'plan-review', approve: 'Go', callId: ToolCallId('plan-' + n) },
  }] });
  const old = plan(1);
  const accept = () => ({ ...identity(card()), ...owner, generation: 2, type: 'plan-review-decision' as const, value: 'approve' as const });
  const previous = accept();
  const current = plan(2);
  await assert.rejects(old, { code: 'ASK_ABORTED' });
  assert.equal((events.at(-2)!.payload as { outcome: string }).outcome, 'replaced');
  assert.equal(bridge.respond(previous), false);
  assert.equal(bridge.respond({ ...accept(), value: 'continue', text: '  ' }), false);
  assert.equal(bridge.respond({ ...accept(), text: 'must never accompany approval' }), true);
  assert.deepEqual(await current, { answers: [{ id: 'review', selected: ['Go'] }] });
});

test('exit_plan_mode applies approval only on an accepted pre-step, distinguishes feedback, close and abort', async t => {
  const { ctx, agent, session, bridge, card } = await harness(t);
  let registry!: AgentToolRegistry;
  ctx.provide('tools', { include(input: AgentToolRegistry) { registry = input; } });
  ctx.provide('systemPrompt', { section() {}, getSectionOrder: () => 1 });
  session.append('plan/mode', { active: true });
  await ctx.plugin(PlanModeController, { section: 'Plan before acting.' });
  session.append('turn/start', { turn: 1 });
  const exit = registry.get(EXIT_PLAN_MODE, agent);
  assert.ok(exit);
  let closed = 0;
  let serial = 0;
  const review = (signal = new AbortController().signal) => {
    const callId = ToolCallId('review-' + ++serial);
    const plan = '# Plan ' + serial + '\n\n- Inspect before changing.';
    const result = exit.execute({ plan }, {
      agent, callId, signal, concludeTurn() { closed++; },
    } as ToolRunContext);
    const payload = card().payload as { questions: { detail: string }[] };
    assert.equal(payload.questions[0]?.detail, plan);
    assert.equal(identity(card()).approvalKey, callId);
    return result;
  };
  const decide = (value: 'approve' | 'close' | 'continue', text?: string) => bridge.respond({
    type: 'plan-review-decision', ...identity(card()), sessionId: owner.sessionId, generation: 2,
    value, ...(text === undefined ? {} : { text }),
  });
  const feedback = review();
  assert.ok(decide('continue', 'Recheck the window'));
  await assert.rejects(feedback, { code: 'PLAN_REVISION_REQUESTED', message: /Recheck the window/ });
  const controller = new AbortController();
  const interrupted = review(controller.signal);
  controller.abort(new UserQuestionError('interrupted', 'ASK_ABORTED'));
  await assert.rejects(interrupted, { code: 'ASK_ABORTED' });
  assert.equal(closed, 0);
  const close = review();
  assert.ok(decide('close'));
  assert.deepEqual(await close, { approved: false });
  assert.equal(closed, 1);
  assert.deepEqual(ctx.planMode.get(agent), { active: true });
  const approval = review();
  assert.ok(decide('approve'));
  assert.deepEqual(await approval, { approved: true });
  assert.deepEqual(ctx.planMode.get(agent), { active: true, pending: false });
  const boundary = (reject: boolean) => agentEvents(ctx, agent).waterfall('agent/pre-step', {
    modelSelection: { provider: 'fixture', model: 'fixture' }, messages: [], turn: 1, step: 2,
    signal: new AbortController().signal,
  }, async () => reject ? { kind: 'reject' as const } : { kind: 'enter' as const, messages: [] });
  await boundary(true);
  assert.deepEqual(ctx.planMode.get(agent), { active: true, pending: false });
  await boundary(false);
  assert.deepEqual(ctx.planMode.get(agent), { active: false });
  assert.equal(closed, 1);
});

test('questionToDto preserves the public fields only', () => {
  assert.deepEqual(questionToDto({ id: 'a', question: 'Q?' }), { id: 'a', question: 'Q?' });
  const item = { id: 'b', question: 'Q2', detail: 'd', header: 'h', multiSelect: true, options: [{ label: 'L', description: 'desc' }] };
  assert.deepEqual(questionToDto(item), item);
});
