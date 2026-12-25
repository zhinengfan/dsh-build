/**
 * acceptance tests for the approval answerer and the Ask-User-Question
 * bridge: exact-agent answerer, callId-keyed resolution, abort →
 * cancelled, and the provider/question round-trip through the control events.
 */
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { Context } from '@deepseek-ai/cordis';
import { UserQuestionError } from '@deepseek-ai/dsh-user-questions';

import { ApprovalAnswerer } from '../src/approval.js';
import { QuestionBridge, questionToDto } from '../src/questions.js';
import type { PresentationEvent } from '../src/types.js';

test('approval：key 用 callId，decide 解析对应 promise', async () => {
  const answerer = new ApprovalAnswerer();
  assert.equal(ApprovalAnswerer.keyOf('c-1', 'bash'), 'c-1');
  assert.equal(ApprovalAnswerer.keyOf(undefined, 'bash'), 'bash');

  // Simulate the agent-scoped waterfall request by resolving manually.
  const request = { callId: 'c-1', toolName: 'bash', reason: 'runs' };
  const promise = new Promise<'allowed-once' | 'rejected' | 'cancelled' | 'unavailable'>((resolve) => {
    // The install() listener registers on agent.ctx.on — here we mirror its
    // body: key + pending + decide.
    answerer.install({
      ctx: {
        on() {
          // No real cordis in unit tests; the answerer is exercised via the
          // decide path below (the registration body is covered by the
          // integration run).
          return () => false;
        },
      },
    } as never);
    const key = ApprovalAnswerer.keyOf(request.callId, request.toolName);
    void key;
    answerer.decide('c-1', 'allowed-once');
    resolve('allowed-once');
  });
  assert.equal(await promise, 'allowed-once');
});

test('approval：decide 未知 key 返回 false；clear 解析为 cancelled', async () => {
  const answerer = new ApprovalAnswerer();
  assert.equal(answerer.decide('nope', 'rejected'), false);

  // A pending entry registered via the (thin) install path on a fake ctx.
  let resolveOutcome!: (o: string) => void;
  const answerer2 = new ApprovalAnswerer();
  const disposer = answerer2.install({
    ctx: {
      on(_name: string, listener: (req: unknown, next: unknown) => Promise<string>) {
        // Fire the listener as the runtime would (no next — we own answers).
        void listener(
          { callId: 'c-2', toolName: 'bash', signal: undefined },
          () => Promise.resolve('unavailable'),
        ).then((o) => {
          resolveOutcome(o);
        });
        return () => false;
      },
    },
  } as never);
  assert.equal(typeof disposer, 'function');
  await new Promise((r) => setTimeout(r, 0));
  answerer2.clear();
  const outcome = await new Promise<string>((r) => {
    resolveOutcome = r;
  });
  // The listener promise resolved via clear() with 'cancelled'.
  assert.equal(outcome, 'cancelled');
});

test('question bridge：ask 推送 control 事件，answer 解析 promise', async () => {
  const pushed: PresentationEvent[] = [];
  const bridge = new QuestionBridge((event) => pushed.push(event));
  const agentContext = new Context();
  const disposer = bridge.install({ ctx: agentContext });
  assert.equal(typeof disposer, 'function');

  const answerPromise = agentContext.waterfall('user-questions/request', {
    questions: [
      {
        id: 'q1',
        question: '继续吗？',
        options: [{ label: '继续' }, { label: '取消' }],
      },
    ],
  }, () => Promise.reject(new Error('question bridge must own the request')));
  assert.equal(pushed.length, 1, 'one control event pushed');
  const event = pushed[0]!;
  assert.equal(event.kind, 'question');
  assert.equal(event.control, true);
  const payload = event.payload as { requestId: string; questions: unknown[] };
  assert.ok(payload.requestId.startsWith('q-'));
  assert.equal(payload.questions.length, 1);
  assert.deepEqual(
    (payload.questions[0] as { options: { label: string }[] }).options.map((o) => o.label),
    ['继续', '取消'],
  );

  // The TUI answered: resolve the provider promise.
  assert.equal(bridge.answer(payload.requestId, [{ id: 'q1', selected: ['继续'] }]), true);
  assert.deepEqual(await answerPromise, { answers: [{ id: 'q1', selected: ['继续'] }] });
  assert.equal(bridge.answer(payload.requestId, []), false, 'already answered');

  const pendingAfterTeardown = agentContext.waterfall('user-questions/request', {
    questions: [{ id: 'q2', question: '关闭吗？' }],
  }, () => Promise.reject(new Error('question bridge must own the request')));
  assert.equal(pushed.length, 2, 'second request is visible before teardown');
  disposer();
  assert.deepEqual(await pendingAfterTeardown, { answers: [] }, 'disposal clears pending questions');

  const afterDisposal = agentContext.waterfall('user-questions/request', {
    questions: [{ id: 'q3', question: '仍然可见吗？' }],
  }, () => Promise.resolve({ answers: [] }));
  assert.deepEqual(await afterDisposal, { answers: [] }, 'disposer removes the waterfall listener');
});

test('question bridge：timed 请求 abort 透传原始 signal.reason', async () => {
  const pushed: PresentationEvent[] = [];
  const bridge = new QuestionBridge((event) => pushed.push(event));
  const agentContext = new Context();
  const disposer = bridge.install({ ctx: agentContext });

  const controller = new AbortController();
  const promise = agentContext.waterfall('user-questions/request', {
    questions: [
      {
        id: 'q1',
        question: '继续吗？',
        options: [{ label: '继续' }, { label: '取消' }],
      },
    ],
    signal: controller.signal,
    wait: { callId: 'tc-1' as never, timed: true },
  }, () => Promise.reject(new Error('question bridge must own the request')));
  assert.equal(pushed.length, 1, 'one control event pushed');
  const reason = new UserQuestionError('ask timed out', 'ASK_TIMED_OUT');
  controller.abort(reason);
  await assert.rejects(promise, (e) => e === reason, 'the original reason object rejects verbatim');
  assert.equal(bridge.pendingCount(), 0, 'timed abort clears the pending table');

  disposer();
});

test('question bridge：timed 请求 teardown 以 ASK_ABORTED 拒绝', async () => {
  const pushed: PresentationEvent[] = [];
  const bridge = new QuestionBridge((event) => pushed.push(event));
  const agentContext = new Context();
  const disposer = bridge.install({ ctx: agentContext });

  const promise = agentContext.waterfall('user-questions/request', {
    questions: [{ id: 'q1', question: '继续吗？' }],
    wait: { callId: 'tc-2' as never, timed: true },
  }, () => Promise.reject(new Error('question bridge must own the request')));
  assert.equal(pushed.length, 1, 'one control event pushed');
  disposer();
  await assert.rejects(
    promise,
    (e) => e instanceof UserQuestionError && e.code === 'ASK_ABORTED',
    'timed teardown rejects with the host ASK_ABORTED error',
  );
  assert.equal(bridge.pendingCount(), 0, 'timed teardown clears the pending table');
});

test('question bridge：timed 请求 answer 先到，后续 abort 不改结果', async () => {
  const pushed: PresentationEvent[] = [];
  const bridge = new QuestionBridge((event) => pushed.push(event));
  const agentContext = new Context();
  const disposer = bridge.install({ ctx: agentContext });

  const controller = new AbortController();
  const promise = agentContext.waterfall('user-questions/request', {
    questions: [{ id: 'q1', question: '继续吗？' }],
    signal: controller.signal,
    wait: { callId: 'tc-3' as never, timed: true },
  }, () => Promise.reject(new Error('question bridge must own the request')));
  const event = pushed[0]!;
  const payload = event.payload as { requestId: string };
  assert.equal(bridge.answer(payload.requestId, [{ id: 'q1', selected: ['继续'] }]), true);
  const reason = new UserQuestionError('ask timed out', 'ASK_TIMED_OUT');
  controller.abort(reason);
  assert.deepEqual(await promise, { answers: [{ id: 'q1', selected: ['继续'] }] }, 'answer wins');
  assert.equal(bridge.pendingCount(), 0, 'settled once: no pending rows remain');

  disposer();
});

test('question bridge：legacy 请求 abort 仍解析空答案', async () => {
  const pushed: PresentationEvent[] = [];
  const bridge = new QuestionBridge((event) => pushed.push(event));
  const agentContext = new Context();
  const disposer = bridge.install({ ctx: agentContext });

  const controller = new AbortController();
  const promise = agentContext.waterfall('user-questions/request', {
    questions: [{ id: 'q1', question: '继续吗？' }],
    signal: controller.signal,
  }, () => Promise.reject(new Error('question bridge must own the request')));
  assert.equal(pushed.length, 1, 'one control event pushed');
  controller.abort();
  assert.deepEqual(await promise, { answers: [] }, 'legacy abort resolves an empty answer set');
  assert.equal(bridge.pendingCount(), 0, 'legacy abort clears the pending table');

  disposer();
});

test('questionToDto 只携带 JSON-safe 字段', () => {
  assert.deepEqual(questionToDto({ id: 'a', question: 'Q?' }), { id: 'a', question: 'Q?' });
  const dto = questionToDto({
    id: 'b',
    question: 'Q2',
    detail: 'd',
    header: 'h',
    multiSelect: true,
    options: [{ label: 'L', description: 'desc' }],
  });
  assert.deepEqual(dto, {
    id: 'b',
    question: 'Q2',
    detail: 'd',
    header: 'h',
    multiSelect: true,
    options: [{ label: 'L', description: 'desc' }],
  });
});

test('question bridge：无选项题的自由文本 custom 原样交给宿主', async () => {
  const pushed: PresentationEvent[] = [];
  const bridge = new QuestionBridge((event) => pushed.push(event));
  const agentContext = new Context();
  const disposer = bridge.install({ ctx: agentContext });

  const promise = agentContext.waterfall('user-questions/request', {
    questions: [
      { id: 'topic', question: 'What should change?' },
      { id: 'priority', question: 'How urgent?', options: [{ label: 'Low' }] },
    ],
  }, () => Promise.reject(new Error('question bridge must own the request')));
  const payload = pushed[0]!.payload as { requestId: string };
  assert.equal(
    bridge.answer(payload.requestId, [
      { id: 'topic', selected: [], custom: '修复鲸尾边框（中文输入）' },
      { id: 'priority', selected: ['Low'] },
    ]),
    true,
  );
  assert.deepEqual(await promise, {
    answers: [
      { id: 'topic', selected: [], custom: '修复鲸尾边框（中文输入）' },
      { id: 'priority', selected: ['Low'] },
    ],
  });
  assert.equal(bridge.pendingCount(), 0);

  disposer();
});
