import { test } from 'node:test';
import assert from 'node:assert/strict';
import type { Agent } from '@deepseek-ai/dsh-agent';
import type { Context, Logger } from '@deepseek-ai/cordis';

import {
  syncQueueItemEdit,
  cancelQueueItem,
  editQueueItem,
  handleAction,
  queueItemEditText,
  sendNowQueueItem,
  viewQueueItem,
  steerQueueItem,
} from '../src/index.js';
import type { RuntimeState } from '../src/index.js';
import { setUiLocale, t } from '../src/i18n.js';
import { clearUnclaimedQueue, resumeUnclaimedQueue } from '../src/runtime/queue-actions.js';
import { CLAIM_RECEIPT_MS, isContextInjection } from '../src/runtime/submission-queue.js';
import { SubmitLane } from '../src/runtime/submit-lane.js';
import { QUEUE_SNAPSHOT_TEXT_MAX, SubmissionQueueProjection } from '../src/runtime/submission-queue.js';
import { AgentTransitionCoordinator } from '../src/runtime/agent-transition.js';
import { adoptLegacyWindow, bindTestWindow, windowOf } from './helpers/window.js';
import type { AgentHandle } from '@deepseek-ai/dsh-agent';

const queueEditLogger = { info() {}, warn() {}, error() {}, debug() {} } as unknown as Logger;

setUiLocale('zh');

function message(id: string, text: string): unknown {
  return { id, content: [{ type: 'text', text }] };
}

/** A live agent scope always exposes both inbox-notification channels. */
const quietCtx = { on: () => () => {} } as unknown as Context;

test('local staging hands off to authoritative Inbox without a duplicate row', async () => {
  const lane = new SubmitLane();
  const projection = new SubmissionQueueProjection();
  const nextTurn: unknown[] = [];
  const agent = { status: 'running', inbox: { nextStep: [], nextTurn } } as unknown as Agent;
  projection.register('m1', 'prompt', 'first');
  lane.enqueue(
    () => true,
    () => { nextTurn.push(message('m1', 'first')); },
    (error) => assert.fail(String(error)),
    undefined,
    { id: 'm1' },
  );
  assert.deepEqual(projection.snapshot(agent, lane).map((item) => item.id), ['m1']);
  await lane.whenIdle();
  const after = projection.snapshot(agent, lane);
  assert.deepEqual(after.map((item) => item.id), ['m1']);
  assert.equal(after[0]?.steerable, true);
});

test('queue rows are server-first: Inbox precedes local staging and handoff keeps the row at the tail', async () => {
  // Grok 的合并队列恒 server-先-local
  // （`sync_from_merged` 先 push 所有可见 server 行再 push local），本地行
  // 不能越过服务端行。DSH 的「server」= host 权威 Inbox（next-step 先于
  // next-turn），「local」= SubmitLane staging；staged 行 handoff 时 append
  // 到 Inbox 尾部，所以它必须显示在 Inbox 行之后，否则呈现序与实际派发序
  // 相反，handoff 时还会从顶部跳到底部。
  const lane = new SubmitLane();
  const projection = new SubmissionQueueProjection();
  const nextStep = [message('s1', 'step input')];
  const nextTurn = [message('t1', 'turn input')];
  const agent = { status: 'running', inbox: { nextStep, nextTurn } } as unknown as Agent;
  projection.register('t1', 'prompt', 'turn input');
  projection.register('img1', 'image', '[1 image] 图');

  let release!: () => void;
  const gate = new Promise<void>((resolve) => { release = resolve; });
  lane.enqueue(() => true, () => gate, (error) => assert.fail(String(error)), undefined, { id: 'img1' });

  assert.deepEqual(
    projection.snapshot(agent, lane).map((item) => item.id),
    ['s1', 't1', 'img1'],
    'Inbox next-step, then next-turn, then local staging',
  );

  // Handoff appends the staged message to the Inbox tail: the row keeps the
  // same position (no duplicate and no jump to the top).
  nextTurn.push(message('img1', '[1 image] 图'));
  assert.deepEqual(
    projection.snapshot(agent, lane).map((item) => item.id),
    ['s1', 't1', 'img1'],
    'the handed-off row stays at the tail',
  );

  release();
  await lane.whenIdle();
});

test('cancel is limited to queued staging and removes it synchronously', async () => {
  const lane = new SubmitLane();
  let release!: () => void;
  const gate = new Promise<void>((resolve) => { release = resolve; });
  lane.enqueue(() => true, () => gate, (error) => assert.fail(String(error)), undefined, { id: 'running' });
  lane.enqueue(() => true, () => {}, (error) => assert.fail(String(error)), undefined, { id: 'queued' });
  await Promise.resolve();
  assert.equal(lane.cancel('running'), false);
  assert.equal(lane.cancel('queued'), true);
  assert.deepEqual(lane.snapshot().map((item) => item.id), ['running']);
  release();
  await lane.whenIdle();
});

test('strict remove-then-steer converges on a claim race without duplicate delivery', () => {
  const queued = message('m1', 'queued');
  const nextTurn = [queued];
  const steered: unknown[] = [];
  let removable = false;
  const agent = {
    status: 'running',
    inbox: {
      nextStep: [],
      nextTurn,
      remove: () => {
        if (!removable) return false;
        nextTurn.length = 0;
        return true;
      },
    },
    steer: (value: unknown) => steered.push(value),
  };
  const state = {
    handle: { agent },
    submitLane: new SubmitLane(),
    queueProjection: new SubmissionQueueProjection(),
    native: null,
    tuiReady: false,
  } as unknown as RuntimeState;
  adoptLegacyWindow(state);

  assert.equal(steerQueueItem(state, 'm1'), false);
  assert.deepEqual(steered, []);
  removable = true;
  assert.equal(steerQueueItem(state, 'm1'), true);
  assert.deepEqual(steered, [queued]);
  assert.equal(steerQueueItem(state, 'm1'), false);
  assert.equal(steered.length, 1);
});

test('cancel falls back from local staging to official Inbox remove', () => {
  let removed = '';
  const state = {
    handle: { agent: { inbox: { remove: (id: string) => { removed = id; return true; } } } },
    submitLane: new SubmitLane(),
    queueProjection: new SubmissionQueueProjection(),
    native: null,
    tuiReady: false,
  } as unknown as RuntimeState;
  adoptLegacyWindow(state);
  assert.equal(cancelQueueItem(state, 'm9'), true);
  assert.equal(removed, 'm9');
});

test('host delivery keeps busy queue and explicit steer paths distinct', async () => {
  const calls: string[] = [];
  const agent = {
    status: 'running',
    inbox: { nextStep: [], nextTurn: [] },
    followup: () => calls.push('queue'),
    steer: () => calls.push('steer'),
  };
  const state = {
    disposed: false,
    inputStopped: false,
    handle: { agent },
    session: null,
    submitLane: new SubmitLane(),
    queueProjection: new SubmissionQueueProjection(),
    transitionCoordinator: new AgentTransitionCoordinator(),
    native: null,
    tuiReady: false,
  } as unknown as RuntimeState;
  adoptLegacyWindow(state);
  const ctx = { get: () => undefined } as unknown as Context;
  const logger = { info() {}, warn() {}, error() {}, debug() {} } as unknown as Logger;

  handleAction(ctx, {} as never, state, logger, { type: 'submit', text: 'ordinary' });
  handleAction(ctx, {} as never, state, logger, { type: 'submit', text: 'explicit', scope: 'steer' });
  await state.submitLane.whenIdle();
  assert.deepEqual(calls, ['queue', 'steer']);
});

test('plugin notice in the Inbox is not a queued submission (cancelled-shell residue)', () => {
  // 纠偏③（golden 发现②/③）: the manual-shell carrier is
  // injected into the Inbox (source.kind 'dsh-build' — our own producer kind
  // in the 0.1.7-rc.2 merge-extensible MessageSourceMap) after a cancelled
  // foreground shell. Counting it kept「· 队列 1」(and a panel row) alive
  // forever; the snapshot must exclude it while user submissions stay.
  const lane = new SubmitLane();
  const projection = new SubmissionQueueProjection();
  const notice = {
    id: 'notice-1',
    content: [{ type: 'text', text: 'Manual Shell result\ncwd: /tmp' }],
    source: { kind: 'dsh-build' },
  };
  const queued = message('m1', '排队真实消息');
  const agent = {
    status: 'idle',
    inbox: { nextStep: [notice], nextTurn: [queued] },
  } as unknown as Agent;
  const items = projection.snapshot(agent, lane);
  assert.deepEqual(items.map((item) => item.id), ['m1'], 'plugin notice excluded, user row kept');
  assert.equal(items[0]?.summary, '排队真实消息');
});


interface CapturedEvent {
  kind: string;
  payload: unknown;
}

function stateWith(
  agent: unknown,
  extra: Partial<RuntimeState> = {},
): { state: RuntimeState; events: CapturedEvent[] } {
  const events: CapturedEvent[] = [];
  const state = {
    handle: { agent },
    session: null,
    submitLane: new SubmitLane(),
    queueProjection: new SubmissionQueueProjection(),
    native: {
      pushEvents: (batch: CapturedEvent[]) => {
        for (const event of batch) events.push({ kind: event.kind, payload: event.payload });
      },
    },
    tuiReady: true,
    ...extra,
  } as unknown as RuntimeState;
  adoptLegacyWindow(state);
  return { state, events };
}

test('edit-load resolves the full staged text and pushes the queue_edit_load control event', () => {
  const agent = { status: 'idle' };
  const { state, events } = stateWith(agent);
  state.queueProjection.register('p1', 'prompt', '完整草稿文本', '完整草稿文本');
  state.submitLane.enqueue(
    () => true,
    () => {},
    () => undefined,
    undefined,
    { id: 'p1', text: '完整草稿文本' },
  );
  assert.equal(queueItemEditText(state, 'p1'), '完整草稿文本');
  assert.equal(editQueueItem(state, 'p1'), true);
  const load = events.find((event) => event.kind === 'queue_edit_load');
  assert.deepEqual(load?.payload, { id: 'p1', text: '完整草稿文本' });
});

test('edit-load resolves persistent Inbox row text and refuses image rows', () => {
  const inboxRow = {
    id: 'm1',
    content: [{ type: 'text', text: '第一行' }, { type: 'text', text: '第二行' }],
  };
  const imageRow = {
    id: 'm2',
    content: [{ type: 'image', source: {} }],
  };
  const agent = {
    status: 'running',
    inbox: { nextStep: [], nextTurn: [inboxRow, imageRow] },
  };
  const { state } = stateWith(agent);
  assert.equal(queueItemEditText(state, 'm1'), '第一行\n第二行');
  assert.equal(editQueueItem(state, 'm1'), true);
  assert.equal(queueItemEditText(state, 'm2'), undefined, 'image rows are not text-editable');
  assert.equal(editQueueItem(state, 'm2'), false);
});

test('live edit replaces a persistent Inbox row in place with the same identity', () => {
  let replacedWith: { messageId: string; text: string; id: string } | undefined;
  const inboxRow = { id: 'm1', content: [{ type: 'text', text: '旧文本' }] };
  const nextTurn = [inboxRow];
  const agent = {
    status: 'idle',
    inbox: {
      nextStep: [],
      nextTurn,
      replace: (messageId: string, replacement: { id: string; content: ReadonlyArray<{ type: string; text?: string }> }) => {
        replacedWith = {
          messageId,
          id: replacement.id,
          text: replacement.content.map((part) => part.text ?? '').join(''),
        };
        const index = nextTurn.findIndex((message) => message.id === messageId);
        if (index < 0) return false;
        nextTurn.splice(index, 1, replacement as unknown as typeof inboxRow);
        return true;
      },
    },
  };
  const { state } = stateWith(agent);
  assert.equal(syncQueueItemEdit(state, 'm1', '编辑后的文本'), 'updated');
  assert.equal(
    syncQueueItemEdit(state, 'm1', '编辑后的文本'),
    'unchanged',
    'the same text is reported unchanged, not rewritten or toasted',
  );
  assert.deepEqual(replacedWith, { messageId: 'm1', id: 'm1', text: '编辑后的文本' });
  // Order/identity are unchanged; the row's real content follows the edit.
  assert.equal(nextTurn[0]?.id, 'm1');
  assert.equal(nextTurn[0]?.content[0]?.text, '编辑后的文本');
  const items = state.queueProjection.snapshot(agent as unknown as Agent, state.submitLane);
  assert.equal(items.length, 1);
  assert.equal(items[0]?.id, 'm1');
  assert.equal(items[0]?.summary, '编辑后的文本');
  assert.equal(queueItemEditText(state, 'm1'), '编辑后的文本');
});

test('live edit writes English and multiline text verbatim to the real row', () => {
  const nextTurn = [{ id: 'm1', content: [{ type: 'text', text: 'old' }] }];
  const agent = {
    status: 'idle',
    inbox: {
      nextStep: [],
      nextTurn,
      replace: (messageId: string, replacement: { id: string; content: ReadonlyArray<{ type: string; text?: string }> }) => {
        const index = nextTurn.findIndex((message) => message.id === messageId);
        if (index < 0) return false;
        nextTurn.splice(index, 1, replacement as unknown as typeof nextTurn[number]);
        return true;
      },
    },
  };
  const { state } = stateWith(agent);
  const text = 'line one\nline two\n';
  assert.equal(syncQueueItemEdit(state, 'm1', text), 'updated');
  assert.equal(nextTurn[0]?.content[0]?.text, text, 'no trim or line folding');
  assert.equal(queueItemEditText(state, 'm1'), text);
  const row = state.queueProjection.snapshot(agent as unknown as Agent, state.submitLane)[0];
  assert.equal(row?.text, text);
});

test('live edit updates a staged row in place and keeps its FIFO position', async () => {
  const delivered: string[] = [];
  const agent = {
    status: 'idle',
    inbox: { nextStep: [], nextTurn: [] },
    followup: (m: { content: [{ text: string }] }) => delivered.push(m.content[0].text),
    steer: () => delivered.push('steer'),
  };
  const { state } = stateWith(agent, {
    transitionCoordinator: new AgentTransitionCoordinator(),
  });
  let releaseBlocker!: () => void;
  const blocker = new Promise<void>((resolve) => { releaseBlocker = resolve; });
  state.submitLane.enqueue(() => true, () => blocker, () => {});
  handleAction({ get: () => undefined } as unknown as Context, {} as never, state, {
    info() {}, warn() {}, error() {}, debug() {},
  } as unknown as Logger, { type: 'submit', text: '原始草稿' });
  const stagedId = state.submitLane.snapshot()[0]!.id;
  assert.equal(state.submitLane.snapshot().length, 1, 'staged before lane run');

  assert.equal(syncQueueItemEdit(state, stagedId, '编辑后的草稿'), 'updated');
  assert.equal(
    syncQueueItemEdit(state, stagedId, '编辑后的草稿'),
    'unchanged',
    'the staged draft is deduped too',
  );
  assert.equal(state.submitLane.textOf(stagedId), '编辑后的草稿');
  assert.equal(queueItemEditText(state, stagedId), '编辑后的草稿');
  assert.equal(state.submitLane.snapshot()[0]!.id, stagedId, 'identity stays');
  assert.equal(
    state.queueProjection.snapshot(agent as unknown as Agent, state.submitLane)[0]?.summary,
    '编辑后的草稿',
    'the row summary follows the live text',
  );
  assert.equal(syncQueueItemEdit(state, stagedId, '第二版'), 'updated');
  assert.equal(state.submitLane.textOf(stagedId), '第二版');
  assert.equal(syncQueueItemEdit(state, stagedId, '   '), 'empty');
  assert.equal(state.submitLane.textOf(stagedId), '第二版', 'empty text never writes');
  assert.equal(syncQueueItemEdit(state, 'missing', 'x'), 'gone');

  releaseBlocker();
  await state.submitLane.whenIdle();
  assert.deepEqual(delivered, ['第二版'], 'the lane delivers the latest in-place draft');
});

test('live edit of a staged row keeps surrounding FIFO order', async () => {
  const delivered: string[] = [];
  const agent = {
    status: 'idle',
    inbox: { nextStep: [], nextTurn: [] },
    followup: (m: { content: [{ text: string }] }) => delivered.push(m.content[0].text),
    steer: () => delivered.push('steer'),
  };
  const { state } = stateWith(agent, {
    transitionCoordinator: new AgentTransitionCoordinator(),
  });
  let releaseBlocker!: () => void;
  const blocker = new Promise<void>((resolve) => { releaseBlocker = resolve; });
  state.submitLane.enqueue(() => true, () => blocker, () => {});
  handleAction({ get: () => undefined } as unknown as Context, {} as never, state, {
    info() {}, warn() {}, error() {}, debug() {},
  } as unknown as Logger, { type: 'submit', text: '第一条' });
  handleAction({ get: () => undefined } as unknown as Context, {} as never, state, {
    info() {}, warn() {}, error() {}, debug() {},
  } as unknown as Logger, { type: 'submit', text: '第二条' });
  const [first, second] = state.submitLane.snapshot();
  assert.equal(syncQueueItemEdit(state, first!.id, '第一条已编辑'), 'updated');
  assert.deepEqual(state.submitLane.snapshot().map((item) => item.id), [first!.id, second!.id]);
  assert.equal(state.submitLane.snapshot()[0]?.text, '第一条已编辑');

  releaseBlocker();
  await state.submitLane.whenIdle();
  assert.deepEqual(delivered, ['第一条已编辑', '第二条']);
});

test('non-text content blocks are never editable or silently dropped by write-back', () => {
  let replaceCalls = 0;
  const fileRow = {
    id: 'f1',
    content: [{ type: 'text', text: 'see attachment' }, { type: 'file', path: 'a.txt' }],
  };
  const nextTurn = [fileRow];
  const agent = {
    status: 'idle',
    inbox: {
      nextStep: [],
      nextTurn,
      replace: () => {
        replaceCalls += 1;
        return true;
      },
    },
  };
  const { state } = stateWith(agent);
  assert.equal(queueItemEditText(state, 'f1'), undefined, 'mixed rows are not editable');
  assert.equal(editQueueItem(state, 'f1'), false);
  assert.equal(syncQueueItemEdit(state, 'f1', 'text only'), 'invalid', 'write-back refuses to drop the file block');
  assert.equal(replaceCalls, 0, 'no text-only replacement was attempted');
  const row = state.queueProjection.snapshot(agent as unknown as Agent, state.submitLane)[0];
  assert.equal(row?.editable, false);
  assert.equal(row?.viewable, true, 'viewing stays available');
});

test('live edit distinguishes host failure, unavailability and a vanished row', () => {
  const row = { id: 'm1', content: [{ type: 'text', text: 'old' }] };
  const nextTurn = [row];
  let throwNext = true;
  const agent = {
    status: 'idle',
    inbox: {
      nextStep: [],
      nextTurn,
      replace: (messageId: string, replacement: { id: string; content: Array<{ text?: string }> }) => {
        if (throwNext) throw new Error('durable append failed');
        const index = nextTurn.findIndex((message) => message.id === messageId);
        if (index < 0) return false;
        nextTurn.splice(index, 1, replacement as unknown as typeof nextTurn[number]);
        return true;
      },
    },
  };
  const { state } = stateWith(agent);
  assert.equal(
    syncQueueItemEdit(state, 'm1', 'changed'),
    'failed',
    'a throwing replace is a failure, not "gone"',
  );
  assert.equal((nextTurn[0]?.content[0] as { text?: string }).text, 'old', 'the row is untouched');
  throwNext = false;
  assert.equal(syncQueueItemEdit(state, 'm1', 'changed'), 'updated', 'retry succeeds once the host recovers');

  // A transiently missing agent/handle is "unavailable", not a vanished row.
  const { state: unavailable } = stateWith(agent);
  windowOf(unavailable)!.handle = null as never;
  assert.equal(syncQueueItemEdit(unavailable, 'm1', 'changed'), 'unavailable');

  // A row moved to next-step was taken by the host for the current turn;
  // that is neither a write failure nor a confirmed successful delivery.
  const { state: takenState } = stateWith({
    status: 'running',
    inbox: {
      nextStep: [{ id: 'm2', content: [{ type: 'text', text: 'old' }] }],
      nextTurn: [],
      replace: () => false,
    },
  });
  assert.equal(syncQueueItemEdit(takenState, 'm2', 'x'), 'taken');

  // A replace that reports false after moving the row to next-step is taken,
  // not gone / failed.
  const moved = { id: 'm3', content: [{ type: 'text', text: 'old' }] };
  const nextStep: unknown[] = [];
  const nextTurnMoved = [moved];
  const { state: movedState } = stateWith({
    status: 'running',
    inbox: {
      nextStep,
      nextTurn: nextTurnMoved,
      replace: () => {
        nextTurnMoved.length = 0;
        nextStep.push(moved);
        return false;
      },
    },
  });
  assert.equal(syncQueueItemEdit(movedState, 'm3', 'x'), 'taken');

  // No id in either authority after the lane disappeared is genuinely gone.
  const { state: goneState } = stateWith({
    status: 'idle',
    inbox: { nextStep: [], nextTurn: [], replace: () => false },
  });
  assert.equal(syncQueueItemEdit(goneState, 'missing', 'x'), 'gone');
});

test('a staged handoff falls through to the same-id Inbox row', () => {
  const nextTurn = [{ id: 'm1', content: [{ type: 'text', text: 'old' }] }];
  const agent = {
    status: 'idle',
    inbox: {
      nextStep: [],
      nextTurn,
      replace: (messageId: string, replacement: { id: string; content: Array<{ text?: string }> }) => {
        const index = nextTurn.findIndex((message) => message.id === messageId);
        if (index < 0) return false;
        nextTurn.splice(index, 1, replacement as unknown as typeof nextTurn[number]);
        return true;
      },
    },
  };
  const lane = {
    snapshot: () => [{ id: 'm1', state: 'running', text: 'old' }],
    textOf: () => 'old',
    editText: () => false,
  };
  const { state } = stateWith(agent, { submitLane: lane as never });
  assert.equal(
    syncQueueItemEdit(state, 'm1', 'after handoff'),
    'updated',
    'the live handoff row stays editable in the Inbox',
  );
  assert.equal((nextTurn[0]?.content[0] as { text?: string }).text, 'after handoff');
});

test('a failed final write is forwarded with its sequence and no success toast', () => {
  const nextTurn = [{ id: 'm1', content: [{ type: 'text', text: 'old' }] }];
  const agent = {
    status: 'idle',
    inbox: {
      nextStep: [],
      nextTurn,
      replace: () => { throw new Error('durable append failed'); },
    },
  };
  const { state, events } = stateWith(agent);
  handleAction({ get: () => undefined } as unknown as Context, {} as never, state, queueEditLogger, {
    type: 'queue-edit-sync', submissionId: 'm1', text: 'changed', scope: 'final-changed', revision: 5,
  });
  assert.deepEqual(events.find((event) => event.kind === 'queue_edit_sync_result')?.payload, {
    id: 'm1', status: 'failed', seq: 5,
  });
  assert.equal(
    events.some((event) => event.kind === 'command_result'),
    false,
    'the host failure is not a success',
  );
});

test('live edit reports unchanged text without writing or claiming success', () => {
  let replaceCalls = 0;
  const nextTurn = [{ id: 'm1', content: [{ type: 'text', text: 'current' }] }];
  const agent = {
    status: 'idle',
    inbox: {
      nextStep: [],
      nextTurn,
      replace: (messageId: string, replacement: { id: string; content: Array<{ text?: string }> }) => {
        replaceCalls += 1;
        const index = nextTurn.findIndex((message) => message.id === messageId);
        if (index < 0) return false;
        nextTurn.splice(index, 1, replacement as unknown as typeof nextTurn[number]);
        return true;
      },
    },
  };
  const { state, events } = stateWith(agent);
  const ctx = { get: () => undefined } as unknown as Context;

  // Same text as the real row: no durable splice and, importantly, no
  // "queue entry updated" toast for a write that never happened.
  handleAction(ctx, {} as never, state, queueEditLogger, {
    type: 'queue-edit-sync', submissionId: 'm1', text: 'current', scope: 'final', revision: 7,
  });
  assert.equal(replaceCalls, 0, 'identical final write is host-deduped');
  assert.equal(
    events.some((event) => event.kind === 'command_result'),
    false,
    'unchanged final write is not a success toast',
  );
  assert.deepEqual(events.at(-1)?.payload, { id: 'm1', status: 'unchanged', seq: 7 });

  // A real per-keystroke write answers the sequence silently; its final
  // retry (still unchanged) also stays silent.
  handleAction(ctx, {} as never, state, queueEditLogger, {
    type: 'queue-edit-sync', submissionId: 'm1', text: 'changed', revision: 8,
  });
  assert.equal(replaceCalls, 1);
  assert.deepEqual(events.at(-1)?.payload, { id: 'm1', status: 'updated', seq: 8 });
  assert.equal(
    events.some((event) => event.kind === 'command_result'),
    false,
    'per-keystroke sync is silent',
  );
  const toastsBeforeFinal = events.filter((event) => event.kind === 'command_result').length;
  handleAction(ctx, {} as never, state, queueEditLogger, {
    type: 'queue-edit-sync', submissionId: 'm1', text: 'changed', scope: 'final-changed', revision: 9,
  });
  assert.equal(replaceCalls, 1, 'final retry is deduped');
  const finalResult = events.find(
    (event) => event.kind === 'queue_edit_sync_result'
      && (event.payload as { seq?: number }).seq === 9,
  );
  assert.deepEqual(finalResult?.payload, { id: 'm1', status: 'unchanged', seq: 9 });
  const finalToast = events.at(-1);
  assert.deepEqual(
    finalToast?.payload,
    { text: t('queue.updated'), outcome: 'success' },
    'a net change that was already written still reports success at finish',
  );
  assert.equal(
    events.filter((event) => event.kind === 'command_result').length,
    toastsBeforeFinal + 1,
  );
});

test('a changed final write toasts only after the real replace', () => {
  let replaceCalls = 0;
  const nextTurn = [{ id: 'm1', content: [{ type: 'text', text: 'current' }] }];
  const agent = {
    status: 'idle',
    inbox: {
      nextStep: [],
      nextTurn,
      replace: (messageId: string, replacement: { id: string; content: Array<{ text?: string }> }) => {
        replaceCalls += 1;
        const index = nextTurn.findIndex((message) => message.id === messageId);
        if (index < 0) return false;
        nextTurn.splice(index, 1, replacement as unknown as typeof nextTurn[number]);
        return true;
      },
    },
  };
  const { state, events } = stateWith(agent);
  handleAction({ get: () => undefined } as unknown as Context, {} as never, state, queueEditLogger, {
    type: 'queue-edit-sync', submissionId: 'm1', text: 'changed', scope: 'final', revision: 3,
  });
  assert.equal(replaceCalls, 1);
  const result = events.find((event) => event.kind === 'queue_edit_sync_result');
  assert.deepEqual(result?.payload, { id: 'm1', status: 'updated', seq: 3 });
  const success = events.find((event) => event.kind === 'command_result');
  assert.deepEqual(success?.payload, { text: t('queue.updated'), outcome: 'success' });
});

test('a gone live-edit write answers Rust with an honest control result', () => {
  const agent = { status: 'idle', inbox: { nextStep: [], nextTurn: [] } };
  const { state, events } = stateWith(agent);
  handleAction({ get: () => undefined } as unknown as Context, {} as never, state, queueEditLogger, {
    type: 'queue-edit-sync', submissionId: 'm1', text: 'lost text', scope: 'final', revision: 4,
  });
  const result = events.find((event) => event.kind === 'queue_edit_sync_result');
  assert.deepEqual(result?.payload, { id: 'm1', status: 'gone', seq: 4 });
  assert.equal(
    events.some((event) => event.kind === 'command_result'),
    false,
    'Rust owns the edit warning; no false success/warning toast is duplicated here',
  );
});

test('send-now promotes the selected row: steer while running, followup when idle', () => {
  const calls: string[] = [];
  const makeAgent = (status: string) => {
    const nextTurn = [{ id: 'm1', content: [{ type: 'text', text: '排队消息' }] }];
    return {
      status,
      inbox: {
        nextStep: [] as unknown[],
        nextTurn,
        remove: (id: string) => {
          if (id !== 'm1') return false;
          nextTurn.length = 0;
          return true;
        },
      },
      steer: () => calls.push('steer'),
      followup: () => calls.push('followup'),
    };
  };
  const running = stateWith(makeAgent('running'));
  assert.deepEqual(sendNowQueueItem(running.state, 'm1'), { status: 'sent', mode: 'steer' });
  assert.deepEqual(calls, ['steer']);
  assert.deepEqual(
    sendNowQueueItem(running.state, 'm1'),
    { status: 'gone' },
    'already removed — no double delivery',
  );

  const idle = stateWith(makeAgent('idle'));
  assert.deepEqual(sendNowQueueItem(idle.state, 'm1'), { status: 'sent', mode: 'followup' });
  assert.deepEqual(calls, ['steer', 'followup']);
});

test('send-now restores the removed row at its original slot when dispatch throws', () => {
  const rows = [message('m1', '第一条'), message('m2', '第二条'), message('m3', '第三条')];
  const nextTurn = [...rows];
  const nextStep: unknown[] = [];
  const spliced: Array<{
    target: string;
    start: number;
    deleteCount: number;
    inserted: unknown[];
  }> = [];
  const idOf = (value: unknown): string => (value as { id: string }).id;
  const agent = {
    status: 'running',
    ctx: quietCtx,
    inbox: {
      get nextTurn() { return nextTurn; },
      nextStep,
      remove: (id: string) => {
        const index = nextTurn.findIndex((candidate) => idOf(candidate) === id);
        if (index < 0) return false;
        nextTurn.splice(index, 1);
        return true;
      },
      splice: (
        target: 'next-turn' | 'next-step',
        start: number,
        deleteCount: number,
        inserted: unknown[],
      ) => {
        spliced.push({ target, start, deleteCount, inserted });
        const list = target === 'next-turn' ? nextTurn : nextStep;
        return list.splice(start, deleteCount, ...inserted);
      },
    },
    steer: () => { throw new Error('host append failed after remove'); },
    followup: () => {},
  };
  const { state } = stateWith(agent);
  state.queueProjection.register('m2', 'prompt', '第二条', '第二条');

  const result = sendNowQueueItem(state, 'm2');
  assert.equal(result.status, 'failed');
  if (result.status !== 'failed') return;
  assert.equal(result.outcome, 'restored');
  assert.match(result.cause, /append failed after remove/);
  assert.deepEqual(nextTurn.map(idOf), ['m1', 'm2', 'm3'], 'row returns to its original slot');
  assert.deepEqual(spliced, [
    { target: 'next-turn', start: 1, deleteCount: 0, inserted: [rows[1]] },
  ]);
  const queueRows = state.queueProjection.snapshot(agent as unknown as Agent, state.submitLane);
  assert.deepEqual(queueRows.map((row) => row.id), ['m1', 'm2', 'm3']);
  assert.equal(queueRows[1]?.summary, '第二条');
});

test('send-now never duplicates a message the host accepted before throwing', () => {
  const row = message('m1', 'queued');
  const nextTurn = [row];
  const nextStep: unknown[] = [];
  const spliced: unknown[] = [];
  const agent = {
    status: 'running',
    ctx: quietCtx,
    inbox: {
      nextTurn,
      nextStep,
      remove: (id: string) => {
        if (id !== 'm1') return false;
        nextTurn.length = 0;
        return true;
      },
      splice: (
        target: 'next-turn' | 'next-step',
        start: number,
        deleteCount: number,
        inserted: unknown[],
      ) => {
        spliced.push({ target, start, deleteCount, inserted });
        return (target === 'next-turn' ? nextTurn : nextStep).splice(start, deleteCount, ...inserted);
      },
    },
    steer: (value: unknown) => {
      // The host insert commits, then the wake path throws.
      nextStep.push(value);
      throw new Error('wake failed after the steer insert');
    },
    followup: () => {},
  };
  const { state } = stateWith(agent);

  const result = sendNowQueueItem(state, 'm1');
  assert.equal(result.status, 'failed');
  if (result.status !== 'failed') return;
  assert.equal(result.outcome, 'restored');
  assert.deepEqual(nextTurn, [], 'the removed row is not copied back');
  assert.deepEqual(nextStep.map((value) => (value as { id: string }).id), ['m1']);
  assert.deepEqual(spliced, [], 'a pending identity is never re-inserted');
});

test('send-now reports an unrecoverable failure instead of silently losing the row', () => {
  const row = message('m1', 'queued');
  const nextTurn = [row];
  const agent = {
    status: 'running',
    ctx: quietCtx,
    inbox: {
      nextTurn,
      nextStep: [] as unknown[],
      remove: (id: string) => {
        if (id !== 'm1') return false;
        nextTurn.length = 0;
        return true;
      },
      splice: () => { throw new Error('durable append failed'); },
    },
    steer: () => { throw new Error('steer failed'); },
    followup: () => {},
  };
  const { state } = stateWith(agent);

  const result = sendNowQueueItem(state, 'm1');
  assert.deepEqual(result, {
    status: 'failed',
    outcome: 'lost',
    cause: 'steer failed',
  });
  assert.deepEqual(nextTurn, []);
});

test('send-now treats a committed write-back as restored even if splice reports an error', () => {
  const row = message('m1', 'queued');
  const nextTurn = [row];
  const agent = {
    status: 'running',
    ctx: quietCtx,
    inbox: {
      nextTurn,
      nextStep: [] as unknown[],
      remove: (id: string) => {
        if (id !== 'm1') return false;
        nextTurn.length = 0;
        return true;
      },
      splice: (
        target: 'next-turn' | 'next-step',
        start: number,
        deleteCount: number,
        inserted: unknown[],
      ) => {
        const list = target === 'next-turn' ? nextTurn : ([] as unknown[]);
        list.splice(start, deleteCount, ...inserted);
        throw new Error('listener threw after the durable insert committed');
      },
    },
    steer: () => { throw new Error('steer failed'); },
    followup: () => {},
  };
  const { state } = stateWith(agent);

  const result = sendNowQueueItem(state, 'm1');
  assert.equal(result.status, 'failed');
  if (result.status !== 'failed') return;
  assert.equal(result.outcome, 'restored', 'the Inbox authority shows the row is back');
  assert.deepEqual(nextTurn.map((value) => (value as { id: string }).id), ['m1']);
});

test('send-now failure receipts distinguish restored, uncertain and lost', () => {
  const makeAgent = (spliceThrows: boolean, observable = true) => {
    const nextTurn = [message('m1', 'queued')];
    return {
      status: 'running',
      ctx: observable ? quietCtx : undefined,
      inbox: {
        nextTurn,
        nextStep: [] as unknown[],
        remove: (id: string) => {
          if (id !== 'm1') return false;
          nextTurn.length = 0;
          return true;
        },
        splice: (...args: unknown[]) => {
          if (spliceThrows) throw new Error('durable append failed');
          nextTurn.push(args[3] as never);
          return [];
        },
      },
      steer: () => { throw new Error('steer failed'); },
      followup: () => {},
    };
  };
  const restored = stateWith(makeAgent(false));
  handleAction(
    { get: () => undefined } as unknown as Context,
    {} as never,
    restored.state,
    queueEditLogger,
    { type: 'queue-send-now', submissionId: 'm1' },
  );
  const restoredReceipt = restored.events.find((event) => event.kind === 'command_result');
  assert.equal((restoredReceipt?.payload as { outcome?: string }).outcome, 'warning');
  assert.equal((restoredReceipt?.payload as { text?: string }).text, t('queue.send_failed_restored'));

  const lost = stateWith(makeAgent(true));
  handleAction(
    { get: () => undefined } as unknown as Context,
    {} as never,
    lost.state,
    queueEditLogger,
    { type: 'queue-send-now', submissionId: 'm1' },
  );
  const lostReceipt = lost.events.find((event) => event.kind === 'command_result');
  assert.equal((lostReceipt?.payload as { outcome?: string }).outcome, 'error');
  assert.equal((lostReceipt?.payload as { toast?: boolean }).toast, true);
  assert.equal((lostReceipt?.payload as { text?: string }).text, t('queue.send_failed_lost'));

  const uncertain = stateWith(makeAgent(false, false));
  handleAction(
    { get: () => undefined } as unknown as Context,
    {} as never,
    uncertain.state,
    queueEditLogger,
    { type: 'queue-send-now', submissionId: 'm1' },
  );
  const uncertainReceipt = uncertain.events.find((event) => event.kind === 'command_result');
  assert.equal((uncertainReceipt?.payload as { outcome?: string }).outcome, 'error');
  assert.equal((uncertainReceipt?.payload as { toast?: boolean }).toast, true);
  assert.equal(
    (uncertainReceipt?.payload as { text?: string }).text,
    t('queue.send_failed_uncertain'),
    'unobservable delivery is reported as uncertain, not as loss',
  );
});

test('send-now treats a thrown undefined as a failure with a non-success receipt', () => {
  const row = message('m1', 'queued');
  const nextTurn = [row];
  const nextStep: unknown[] = [];
  const agent = {
    status: 'running',
    ctx: quietCtx,
    inbox: {
      nextTurn,
      nextStep,
      remove: (id: string) => {
        if (id !== 'm1') return false;
        nextTurn.length = 0;
        return true;
      },
      splice: (target: string, start: number, deleteCount: number, inserted: unknown[]) => {
        const list = target === 'next-turn' ? nextTurn : nextStep;
        return list.splice(start, deleteCount, ...inserted);
      },
    },
    // `catch (error)` must not use the thrown value itself as the sentinel:
    // `throw undefined` still means the dispatch failed.
    steer: () => { throw undefined; },
    followup: () => {},
  };
  const { state, events } = stateWith(agent);

  handleAction(
    { get: () => undefined } as unknown as Context,
    {} as never,
    state,
    queueEditLogger,
    { type: 'queue-send-now', submissionId: 'm1' },
  );
  const receipt = events.find((event) => event.kind === 'command_result');
  assert.equal((receipt?.payload as { outcome?: string }).outcome, 'warning');
  assert.equal((receipt?.payload as { text?: string }).text, t('queue.send_failed_restored'));
  assert.deepEqual(nextTurn.map((value) => (value as { id: string }).id), ['m1']);
});

test('send-now reports the actual next-turn landing and keeps image metadata when lifecycle forgets on remove', () => {
  const row = {
    id: 'm1',
    content: [{ type: 'image', attachment: { ref: 'img-1' } }, { type: 'text', text: '保留摘要' }],
  };
  const nextTurn: unknown[] = [row];
  const nextStep: unknown[] = [];
  // Production lifecycle forgets a row's projection metadata on the
  // `agent/inbox/discarded` event emitted by our own remove.
  let state: RuntimeState;
  const agent = {
    status: 'running',
    inbox: {
      nextTurn,
      nextStep,
      remove: (id: string) => {
        if (id !== 'm1') return false;
        nextTurn.length = 0;
        state.queueProjection.forget(id);
        return true;
      },
      splice: (target: string, start: number, deleteCount: number, inserted: unknown[]) => {
        const list = target === 'next-turn' ? nextTurn : nextStep;
        return list.splice(start, deleteCount, ...inserted);
      },
    },
    // The pinned host's abort window silently moves `steer` to next-turn
    // without throwing and without a distinguishable return value.
    steer: (value: unknown) => { nextTurn.push(value); },
    followup: () => {},
  };
  const created = stateWith(agent);
  state = created.state;
  const events = created.events;
  state.queueProjection.register('m1', 'image', '保留摘要', '保留摘要');

  handleAction(
    { get: () => undefined } as unknown as Context,
    {} as never,
    state,
    queueEditLogger,
    { type: 'queue-send-now', submissionId: 'm1' },
  );
  const receipt = events.find((event) => event.kind === 'command_result');
  assert.equal((receipt?.payload as { outcome?: string }).outcome, 'success');
  assert.equal(
    (receipt?.payload as { text?: string }).text,
    t('queue.sent_followup'),
    'a row that landed in next-turn is not reported as merged into the current turn',
  );
  assert.ok(
    !String((receipt?.payload as { text?: string }).text).includes('下一回合'),
    'a tail-inserted next-turn row must not promise it is the next turn',
  );
  const projected = state.queueProjection
    .snapshot(agent as unknown as Agent, state.submitLane)
    .find((item) => item.id === 'm1');
  assert.equal(projected?.kind, 'image', 'the pre-remove image kind survives the lifecycle forget');
  assert.equal(projected?.summary, '保留摘要', 'the pre-remove summary survives the lifecycle forget');
});

test('send-now never resurrects an identity the host claimed before throwing', () => {
  const listeners = new Map<string, Set<(payload: unknown) => void>>();
  const ctx = {
    on(name: string, listener: (payload: unknown) => void) {
      const set = listeners.get(name) ?? new Set<(payload: unknown) => void>();
      set.add(listener);
      listeners.set(name, set);
      return () => { set.delete(listener); };
    },
  };
  const emit = (name: string, payload: unknown): void => {
    for (const listener of [...(listeners.get(name) ?? [])]) listener(payload);
  };
  const row = message('m1', 'queued');
  const nextTurn = [row];
  const spliced: unknown[] = [];
  const agent = {
    status: 'running',
    ctx,
    inbox: {
      nextTurn,
      nextStep: [] as unknown[],
      remove: (id: string) => {
        if (id !== 'm1') return false;
        nextTurn.length = 0;
        return true;
      },
      splice: (...args: unknown[]) => { spliced.push(args); return []; },
    },
    steer: (value: unknown) => {
      // Real host behaviour: the step input is claimed (pure delete) before
      // this seam can throw. The public notification is the authority.
      emit('agent/inbox/claimed', { agent, message: value });
      throw new Error('throw after the host claimed the step input');
    },
    followup: () => {},
  };
  const { state } = stateWith(agent);

  const result = sendNowQueueItem(state, 'm1');
  assert.deepEqual(result, { status: 'sent', mode: 'steer' });
  assert.deepEqual(nextTurn, [], 'the claimed identity is not written back');
  assert.deepEqual(spliced, [], 'a delivered identity is never re-inserted');
});

test('send-now restores relative to surviving neighbours under a synchronous prepend', () => {
  const a = message('a', 'A');
  const target = message('t', 'TARGET');
  const b = message('b', 'B');
  const injected = message('i', 'INJECTED');
  const nextTurn = [a, target, b];
  const agent = {
    status: 'running',
    ctx: quietCtx,
    inbox: {
      nextTurn,
      nextStep: [] as unknown[],
      remove: (id: string) => {
        const index = nextTurn.findIndex((value) => (value as { id: string }).id === id);
        if (index < 0) return false;
        nextTurn.splice(index, 1);
        return true;
      },
      splice: (targetList: string, start: number, deleteCount: number, inserted: unknown[]) => {
        const list = targetList === 'next-turn' ? nextTurn : [];
        return list.splice(start, deleteCount, ...inserted);
      },
    },
    // A synchronous listener reacts to the remove and prepends a row before
    // the catch block restores; the captured index alone would misorder.
    steer: () => {
      nextTurn.unshift(injected);
      throw new Error('sync listener prepended before restore');
    },
    followup: () => {},
  };
  const { state } = stateWith(agent);

  const result = sendNowQueueItem(state, 't');
  assert.equal(result.status, 'failed');
  if (result.status !== 'failed') return;
  assert.equal(result.outcome, 'restored');
  assert.deepEqual(
    nextTurn.map((value) => (value as { id: string }).id),
    ['i', 'a', 't', 'b'],
    'the target keeps its original position relative to its neighbours',
  );
});

test('send-now tells the user an idle restored row will not resume by itself', () => {
  const row = message('m1', 'queued');
  const nextTurn = [row];
  const agent = {
    status: 'idle',
    ctx: quietCtx,
    inbox: {
      nextTurn,
      nextStep: [] as unknown[],
      remove: (id: string) => {
        if (id !== 'm1') return false;
        nextTurn.length = 0;
        return true;
      },
      splice: (target: string, start: number, deleteCount: number, inserted: unknown[]) => {
        const list = target === 'next-turn' ? nextTurn : [];
        return list.splice(start, deleteCount, ...inserted);
      },
    },
    steer: () => {},
    followup: () => { throw new Error('wake failed before the turn started'); },
  };
  const { state, events } = stateWith(agent);

  handleAction(
    { get: () => undefined } as unknown as Context,
    {} as never,
    state,
    queueEditLogger,
    { type: 'queue-send-now', submissionId: 'm1' },
  );
  const receipt = events.find((event) => event.kind === 'command_result');
  assert.equal((receipt?.payload as { outcome?: string }).outcome, 'warning');
  assert.equal(
    (receipt?.payload as { text?: string }).text,
    t('queue.send_failed_restored_idle'),
    'an idle restored row needs a later wake; the receipt must say so',
  );
  assert.deepEqual(nextTurn.map((value) => (value as { id: string }).id), ['m1']);
});

test('send-now never blind-inserts when the notification channels are unavailable', () => {
  const row = message('m1', 'queued');
  const nextTurn = [row];
  const spliced: unknown[] = [];
  const agent = {
    status: 'running',
    // Controlled seam: no `agent.ctx`. A live pinned host always exposes it,
    // but absence must fail closed instead of inventing "not delivered".
    inbox: {
      nextTurn,
      nextStep: [] as unknown[],
      remove: (id: string) => {
        if (id !== 'm1') return false;
        nextTurn.length = 0;
        return true;
      },
      splice: (...args: unknown[]) => { spliced.push(args); return []; },
    },
    steer: () => { throw new Error('unobservable handoff failed'); },
    followup: () => {},
  };
  const { state } = stateWith(agent);

  const result = sendNowQueueItem(state, 'm1');
  assert.deepEqual(result, {
    status: 'failed',
    outcome: 'uncertain',
    cause: 'unobservable handoff failed',
  });
  assert.deepEqual(spliced, [], 'an unobservable delivery is never written back');
  assert.deepEqual(nextTurn, []);
});

test('send-now does not blind-insert when remove throws after committing', () => {
  const row = message('m1', 'queued');
  const nextTurn = [row];
  const spliced: unknown[] = [];
  const agent = {
    status: 'running',
    inbox: {
      nextTurn,
      nextStep: [] as unknown[],
      remove: (id: string) => {
        if (id !== 'm1') return false;
        nextTurn.length = 0;
        throw new Error('remove failed after commit');
      },
      splice: (...args: unknown[]) => { spliced.push(args); return []; },
    },
    steer: () => {},
    followup: () => {},
  };
  const { state } = stateWith(agent);

  const result = sendNowQueueItem(state, 'm1');
  assert.deepEqual(result, {
    status: 'failed',
    outcome: 'uncertain',
    cause: 'remove failed after commit',
  });
  assert.deepEqual(spliced, [], 'a committed-but-unobserved remove is not retried');
  assert.deepEqual(nextTurn, []);
});

test('send-now refuses staged rows: the submit lane already delivers them next', () => {
  const agent = { status: 'idle', inbox: { nextStep: [], nextTurn: [] } };
  const { state } = stateWith(agent);
  state.queueProjection.register('p1', 'prompt', '排队文本', '排队文本');
  state.submitLane.enqueue(() => true, () => {}, () => undefined, undefined, { id: 'p1' });
  assert.deepEqual(sendNowQueueItem(state, 'p1'), { status: 'gone' });
});

test('large queue text stays out of snapshots and is fetched once on demand', async () => {
  const lane = new SubmitLane();
  const projection = new SubmissionQueueProjection();
  const longText = 'L'.repeat(QUEUE_SNAPSHOT_TEXT_MAX + 1);
  const nextTurn = [message('big', longText)];
  const agent = { status: 'running', inbox: { nextStep: [], nextTurn } } as unknown as Agent;

  const row = projection.snapshot(agent, lane).find((item) => item.id === 'big');
  assert.equal(row?.text, undefined, 'large text is not repeated in every snapshot');
  assert.equal(row?.viewable, true);
  assert.equal(row?.editable, true, 'edit still resolves the full text on demand');

  const { state, events } = stateWith(agent);
  assert.equal(viewQueueItem(state, 'big'), true);
  const load = events.find((event) => event.kind === 'queue_view_load');
  assert.equal((load?.payload as { id?: string }).id, 'big');
  assert.equal((load?.payload as { text?: string }).text, longText);
});

test('queue snapshot exposes full text and capability bits without a second authority', async () => {
  const lane = new SubmitLane();
  const projection = new SubmissionQueueProjection();
  const longText = '长消息正文'.repeat(40);
  const nextTurn = [message('t1', longText), { id: 'img1', content: [{ type: 'image' }] }];
  const nextStep = [message('s1', '转向正文')];
  const agent = { status: 'running', inbox: { nextStep, nextTurn } } as unknown as Agent;

  const rows = projection.snapshot(agent, lane);
  const textRow = rows.find((item) => item.id === 't1');
  assert.equal(textRow?.text, longText, 'full text survives the 120-column summary bound');
  assert.equal(textRow?.summary.endsWith('…'), true, 'summary stays bounded');
  assert.equal(textRow?.editable, true);
  assert.equal(textRow?.viewable, true);
  assert.equal(textRow?.steerable, true);

  const steerRow = rows.find((item) => item.id === 's1');
  assert.equal(steerRow?.kind, 'steer', 'next-step is presented as steer, not queue');
  assert.equal(steerRow?.text, '转向正文');
  assert.equal(steerRow?.editable, false, 'a steer already attached to the turn is not rewritten');
  assert.equal(steerRow?.viewable, true);
  assert.equal(steerRow?.steerable, false);

  const imageRow = rows.find((item) => item.id === 'img1');
  assert.equal(imageRow?.text, undefined);
  assert.equal(imageRow?.editable, false);
  assert.equal(imageRow?.viewable, false);

  // A staged prompt carries the same full text the lane will hand off.
  projection.register('p1', 'prompt', '本地排队', longText);
  let release!: () => void;
  const gate = new Promise<void>((resolve) => { release = resolve; });
  lane.enqueue(() => true, () => gate, () => undefined, undefined, { id: 'p1', text: longText });
  const staged = projection.snapshot(agent, lane).find((item) => item.id === 'p1');
  assert.equal(staged?.text, longText);
  assert.equal(staged?.editable, true);
  assert.equal(staged?.viewable, true);
  assert.equal(lane.editText('p1', '实时编辑后的草稿'), true);
  const edited = projection.snapshot(agent, lane).find((item) => item.id === 'p1');
  assert.equal(edited?.id, 'p1', 'the staged row keeps its identity and FIFO slot');
  assert.equal(edited?.text, '实时编辑后的草稿');
  release();
  await lane.whenIdle();
});


function pauseHarness(rows: { nextStep?: unknown[]; nextTurn: unknown[]; status?: string }): {
  state: RuntimeState;
  events: CapturedEvent[];
  calls: string[];
  nextTurn: unknown[];
  nextStep: unknown[];
} {
  const nextStep = rows.nextStep ?? [];
  const nextTurn = rows.nextTurn;
  const calls: string[] = [];
  const agent = {
    status: rows.status ?? 'idle',
    inbox: {
      get nextStep() {
        return nextStep;
      },
      get nextTurn() {
        return nextTurn;
      },
      remove: (id: string) => {
        const index = nextTurn.findIndex((message) => (message as { id: string }).id === id);
        if (index < 0) return false;
        nextTurn.splice(index, 1);
        return true;
      },
      append: (target: string, message: unknown) => {
        if (target !== 'next-turn') return;
        nextTurn.push(message);
      },
      splice: (target: string, start: number, deleteCount: number, inserted: unknown[]) => {
        if (target !== 'next-turn') return;
        nextTurn.splice(start, deleteCount, ...inserted);
      },
    },
    followup: (message: unknown) => {
      const id = (message as { id: string }).id;
      calls.push(`followup:${id}`);
      // The pinned host claims the dispatched head at the turn boundary.
      const index = nextTurn.findIndex((candidate) => (candidate as { id: string }).id === id);
      if (index >= 0) nextTurn.splice(index, 1);
    },
    steer: (message: unknown) => calls.push(`steer:${(message as { id: string }).id}`),
  };
  const { state, events } = stateWith(agent);
  return { state, events, calls, nextTurn, nextStep };
}

test('queue snapshot names the observable authority states', () => {
  const lane = new SubmitLane();
  const projection = new SubmissionQueueProjection();
  projection.register('t1', 'prompt', 'turn');
  projection.register('p1', 'prompt', 'staged', 'staged');
  const agent = {
    status: 'running',
    inbox: { nextStep: [message('s1', 'steer')], nextTurn: [message('t1', 'turn')] },
  } as unknown as Agent;
  lane.enqueue(() => true, () => new Promise<void>(() => {}), () => undefined, undefined, {
    id: 'p1',
    text: 'staged',
  });
  const phases = projection.snapshot(agent, lane).map((item) => [item.id, item.phase]);
  assert.deepEqual(phases, [
    ['s1', 'host-stepped'],
    ['t1', 'host-queued'],
    ['p1', 'staged'],
  ]);
});

test('resume dispatches exactly the unclaimed tail and leaves every other row in place', () => {
  const first = { id: 'm1', content: [{ type: 'text', text: '第一条' }, { type: 'image' }] };
  const second = { id: 'm2', content: [{ type: 'text', text: '第二条' }] };
  const claimed = { id: 's1', content: [{ type: 'text', text: '已插话' }] };
  const { state, calls, nextTurn, nextStep } = pauseHarness({
    nextStep: [claimed],
    nextTurn: [first, second],
  });
  const result = resumeUnclaimedQueue(state, queueEditLogger);
  assert.equal(result.status, 'resent');
  assert.equal(result.itemId, 'm2', 'the tail wakes the driver; head order is kept');
  assert.equal(result.remaining, 1, 'only the untouched head remains queued');
  assert.deepEqual(calls, ['followup:m2']);
  assert.deepEqual(
    nextTurn.map((message) => (message as { id: string }).id),
    ['m1'],
    'the untouched row keeps its slot, identity and attachments',
  );
  assert.deepEqual(nextStep, [claimed], 'claimed next-step rows are never touched');
  assert.equal((first.content as unknown[]).length, 2, 'the head attachment is intact');
});

test('a claimed identity that leaves the queue during the pass is never re-dispatched', () => {
  const first = message('m1', '第一条');
  const second = message('m2', '第二条');
  const { state, calls, nextTurn } = pauseHarness({ nextTurn: [first, second] });
  // The host claims the tail between our pick and our remove.
  const inbox = (state as unknown as { handle: { agent: { inbox: { remove: (id: string) => boolean } } } })
    .handle.agent.inbox;
  const remove = inbox.remove;
  inbox.remove = (id: string) => {
    const index = nextTurn.findIndex((message) => (message as { id: string }).id === id);
    if (index < 0) return false;
    nextTurn.splice(index, 1);
    return true;
  };
  // Claim m2 before the dispatch (a synchronous listener before our call).
  nextTurn.pop();
  const result = resumeUnclaimedQueue(state, queueEditLogger);
  assert.equal(result.status, 'resent');
  assert.deepEqual(calls, ['followup:m1']);
  assert.deepEqual(nextTurn, [], 'nothing was resurrected');
  void remove;
});

test('a repeated resume press never re-dispatches the identity already sent', () => {
  const first = message('m1', '第一条');
  const second = message('m2', '第二条');
  const { state, calls, nextTurn } = pauseHarness({ nextTurn: [first, second] });
  const agent = (state as unknown as { handle: { agent: { followup: (message: unknown) => void } } })
    .handle.agent;
  agent.followup = (message: unknown) => {
    calls.push(`followup:${(message as { id: string }).id}`);
  };
  const firstResult = resumeUnclaimedQueue(state, queueEditLogger);
  assert.equal(firstResult.status, 'resent');
  assert.equal((firstResult as { itemId: string }).itemId, 'm2');
  assert.deepEqual(nextTurn.map((message) => (message as { id: string }).id), ['m1']);
  const secondResult = resumeUnclaimedQueue(state, queueEditLogger);
  assert.equal(secondResult.status, 'resent');
  assert.deepEqual(
    calls,
    ['followup:m2', 'followup:m1'],
    'each identity is dispatched at most once',
  );
  assert.equal(
    resumeUnclaimedQueue(state, queueEditLogger).status,
    'empty',
    'an empty queue has nothing left to re-dispatch',
  );
});

test('a throw after the host claimed the dispatched row never re-inserts it', () => {
  const first = message('m1', '第一条');
  const second = message('m2', '第二条');
  const { state, calls, nextTurn } = pauseHarness({ nextTurn: [first, second] });
  const agent = (state as unknown as {
    handle: { agent: { followup: (message: unknown) => void } };
  }).handle.agent;
  const ctxListeners: Array<(payload: { agent?: unknown; message?: unknown }) => void> = [];
  (agent as unknown as { ctx: unknown }).ctx = {
    on: (_name: string, listener: (payload: { agent?: unknown; message?: unknown }) => void) => {
      ctxListeners.push(listener);
      return () => {};
    },
  };
  agent.followup = (message: unknown) => {
    // The pinned host claims the identity, then throws.
    const claimedId = (message as { id: string }).id;
    calls.push(`followup:${claimedId}`);
    for (const listener of ctxListeners) listener({ agent, message });
    throw new Error('host claimed then refused');
  };
  const result = resumeUnclaimedQueue(state, queueEditLogger);
  assert.equal(result.status, 'resent', 'a claimed delivery is reported as sent');
  assert.deepEqual(
    nextTurn.map((message) => (message as { id: string }).id),
    ['m1'],
    'the claimed identity is not re-inserted',
  );
});

test('a throw with no usable evidence channel is never blind-inserted', () => {
  const first = message('m1', '第一条');
  const { state, calls, nextTurn } = pauseHarness({ nextTurn: [first] });
  const agent = (state as unknown as { handle: { agent: { followup: () => void } } }).handle.agent;
  // No `ctx.on` at all: both channels are unavailable.
  agent.followup = () => {
    calls.push('followup');
    throw new Error('refused after an unknown point');
  };
  const result = resumeUnclaimedQueue(state, queueEditLogger);
  assert.equal(result.status, 'failed');
  assert.equal((result as { outcome: string }).outcome, 'uncertain');
  assert.deepEqual(nextTurn, [], 'uncertainty is reported, never re-inserted');
});

test('a discard notification after the throw is not resurrected', () => {
  const first = message('m1', '第一条');
  const { state, nextTurn } = pauseHarness({ nextTurn: [first] });
  const agent = (state as unknown as {
    handle: { agent: { followup: () => void } };
  }).handle.agent;
  const listeners: Array<{ name: string; run: (payload: { agent?: unknown; message?: unknown }) => void }> = [];
  (agent as unknown as { ctx: unknown }).ctx = {
    on: (name: string, listener: (payload: { agent?: unknown; message?: unknown }) => void) => {
      listeners.push({ name, run: listener });
      return () => {};
    },
  };
  agent.followup = () => {
    for (const listener of listeners) {
      if (listener.name === 'agent/inbox/discarded') listener.run({ agent, message: first });
    }
    throw new Error('canceled while dispatching');
  };
  const result = resumeUnclaimedQueue(state, queueEditLogger);
  assert.equal(result.status, 'failed');
  assert.equal((result as { outcome: string }).outcome, 'discarded');
  assert.deepEqual(nextTurn, [], 'a discarded identity is never brought back');
});

test('resume refuses while a turn runs and when the session is switching', () => {
  const { state, calls } = pauseHarness({ nextTurn: [message('m1', 'a')], status: 'running' });
  assert.equal(resumeUnclaimedQueue(state, queueEditLogger).status, 'running');
  assert.deepEqual(calls, []);
  const idle = pauseHarness({ nextTurn: [message('m1', 'a')] });
  idle.state.transitionCoordinator = { inProgress: true } as never;
  assert.equal(resumeUnclaimedQueue(idle.state, queueEditLogger).status, 'unavailable');
  assert.deepEqual(idle.calls, []);
});

test('clear removes staged drafts and unclaimed rows but keeps claimed ones', () => {
  const lane = new SubmitLane();
  const projection = new SubmissionQueueProjection();
  const nextTurn = [message('m1', '未认领'), message('m2', '未认领二')];
  const nextStep = [message('s1', '已认领')];
  const calls: string[] = [];
  const agent = {
    status: 'idle',
    inbox: {
      nextStep,
      nextTurn,
      remove: (id: string) => {
        const index = nextTurn.findIndex((message) => (message as { id: string }).id === id);
        if (index < 0) return false;
        nextTurn.splice(index, 1);
        return true;
      },
    },
    followup: () => calls.push('followup'),
  };
  const { state } = stateWith(agent, { submitLane: lane, queueProjection: projection });
  projection.register('p1', 'prompt', '本地草稿', '本地草稿');
  lane.enqueue(() => true, () => new Promise<void>(() => {}), () => undefined, undefined, {
    id: 'p1',
    text: '本地草稿',
  });
  const tally = clearUnclaimedQueue(state);
  assert.deepEqual(tally, { staged: 1, host: 2, claimed: 0, failed: 0, injected: 0 });
  assert.deepEqual(nextTurn, []);
  assert.deepEqual(nextStep, [message('s1', '已认领')], 'claimed rows stay');
  assert.equal(lane.snapshot().length, 0, 'the staged draft is cancelled');
  assert.deepEqual(calls, []);
});

test('clear reports a row whose removal the host refuses', () => {
  const nextTurn = [message('m1', '不退让')];
  const agent = {
    status: 'idle',
    inbox: { nextStep: [], nextTurn, remove: () => false },
  };
  const { state } = stateWith(agent);
  const tally = clearUnclaimedQueue(state);
  assert.deepEqual(tally, { staged: 0, host: 0, claimed: 0, failed: 1, injected: 0 });
  assert.equal(nextTurn.length, 1, 'the refused row is honestly still queued');
});


test('a real claim becomes a short non-actionable receipt row', () => {
  const projection = new SubmissionQueueProjection();
  const nextTurn = [message('q1', 'queued row')];
  const agent = { status: 'running', inbox: { nextStep: [], nextTurn } } as unknown as Agent;
  projection.register('q1', 'prompt', 'queued row');
  assert.equal(projection.snapshot(agent, new SubmitLane())[0]?.phase, 'host-queued');

  // The host removes the identity, then announces the claim.
  nextTurn.pop();
  const claimedAt = Date.now();
  projection.noteClaim('q1', message('q1', 'queued row'), claimedAt);
  const rows = projection.snapshot(agent, new SubmitLane());
  const receipt = rows.find((row) => row.id === 'q1');
  assert.equal(receipt?.phase, 'host-claimed');
  assert.equal(receipt?.cancellable, false, 'a receipt is never actionable');
  assert.equal(receipt?.steerable, false);
  assert.equal(receipt?.editable, false);
  assert.equal(receipt?.viewable, false);
  assert.deepEqual(
    projection.claimReceipts(claimedAt + 50).map((row) => row.id),
    ['q1'],
  );
  // Expiry: after the receipt window the row disappears instead of lingering.
  projection.pruneClaims(claimedAt + CLAIM_RECEIPT_MS);
  assert.deepEqual(projection.claimReceipts(claimedAt + CLAIM_RECEIPT_MS), []);
});

test('a distinct steer claim is presented as steered, never as queued', () => {
  const projection = new SubmissionQueueProjection();
  const agent = { status: 'running', inbox: { nextStep: [], nextTurn: [] } } as unknown as Agent;
  projection.register('s1', 'steer', '转向当前回合');
  const steeredAt = Date.now();
  projection.noteClaim('s1', message('s1', '转向当前回合'), steeredAt);
  const row = projection.snapshot(agent, new SubmitLane()).find((item) => item.id === 's1');
  assert.equal(row?.phase, 'host-claimed');
  assert.equal(row?.kind, 'steer');
  assert.equal(projection.claimReceipts(steeredAt + 50)[0]?.kind, 'steer');
});

test('clear never touches a claimed identity and reports only what it removed', () => {
  const projection = new SubmissionQueueProjection();
  const nextTurn = [message('m1', '未认领')];
  const nextStep = [message('s1', '已附着当前回合')];
  const agent = {
    status: 'idle',
    inbox: {
      nextStep,
      nextTurn,
      remove: (id: string) => {
        const index = nextTurn.findIndex((item) => (item as { id: string }).id === id);
        if (index < 0) return false;
        nextTurn.splice(index, 1);
        return true;
      },
    },
    followup: () => assert.fail('clear must never dispatch'),
  };
  const { state } = stateWith(agent, { queueProjection: projection });
  projection.register('m1', 'prompt', '未认领');
  projection.noteClaim('s1', message('s1', '已附着当前回合'), Date.now());
  const tally = clearUnclaimedQueue(state);
  assert.deepEqual(tally, { staged: 0, host: 1, claimed: 0, failed: 0, injected: 0 });
  assert.deepEqual(nextTurn, []);
  assert.deepEqual(nextStep, [message('s1', '已附着当前回合')]);
  assert.deepEqual(
    projection.claimReceipts().map((row) => row.id),
    ['s1'],
    'the claimed receipt survives a clear (it is not in the Inbox any more)',
  );
});

test('resume and clear act only on the CURRENT session after a switch', () => {
  // Old agent still holds rows; the live window now points at a new agent.
  const oldTurn = [message('old1', '旧会话排队')];
  const oldAgent = {
    status: 'idle',
    inbox: { nextStep: [], nextTurn: oldTurn, remove: () => true },
    followup: () => assert.fail('the old session must never be dispatched'),
  };
  const newTurn = [message('new1', '新会话排队')];
  const calls: string[] = [];
  const newAgent = {
    status: 'idle',
    inbox: {
      nextStep: [],
      nextTurn: newTurn,
      remove: (id: string) => {
        const index = newTurn.findIndex((item) => (item as { id: string }).id === id);
        if (index < 0) return false;
        newTurn.splice(index, 1);
        return true;
      },
      append: () => undefined,
      splice: () => undefined,
    },
    followup: (item: unknown) => calls.push(`followup:${(item as { id: string }).id}`),
  };
  const { state } = stateWith(newAgent);
  // Rebind the live window to the new agent, keeping the old rows alive.
  bindTestWindow(state, { handle: { agent: newAgent } as unknown as AgentHandle });
  void oldAgent;
  const resumed = resumeUnclaimedQueue(state, queueEditLogger);
  assert.equal(resumed.status, 'resent');
  assert.deepEqual(calls, ['followup:new1']);
  assert.deepEqual(
    oldTurn.map((item) => (item as { id: string }).id),
    ['old1'],
    'the old session queue is untouched',
  );
  const cleared = clearUnclaimedQueue(state);
  assert.equal(cleared.host + cleared.staged, 0, 'nothing left in the current session');
});


function injected(id: string, text: string): unknown {
  return {
    id,
    content: [{ type: 'text', text }],
    source: { kind: 'dsh-build' },
  };
}

test('resume never dispatches a host injection and never hops a user row over it', () => {
  const user = message('u1', '真实用户排队');
  const host = injected('h1', 'manual shell carrier');
  const { state, calls, nextTurn } = pauseHarness({ nextTurn: [user, host] });
  const result = resumeUnclaimedQueue(state, queueEditLogger);
  assert.equal(result.status, 'blocked', 'a non-user tail has no safe wake seam');
  assert.deepEqual(calls, [], 'nothing was dispatched');
  assert.deepEqual(
    nextTurn.map((item) => (item as { id: string }).id),
    ['u1', 'h1'],
    'the user row did not jump past the injected tail',
  );
  assert.equal((result as { remaining: number }).remaining, 1, 'remaining counts user rows only');
});

test('resume dispatches the tail when it is a real user row, even with injections above', () => {
  const host = injected('h1', 'manual shell carrier');
  const user = message('u1', '真实用户排队');
  const { state, calls, nextTurn } = pauseHarness({ nextTurn: [host, user] });
  const result = resumeUnclaimedQueue(state, queueEditLogger);
  assert.equal(result.status, 'resent');
  assert.deepEqual(calls, ['followup:u1']);
  assert.deepEqual(nextTurn.map((item) => (item as { id: string }).id), ['h1']);
});

test('clear keeps host injections and reports the real user-row counts', () => {
  const user = message('u1', '用户一');
  const host = injected('h1', 'manual shell carrier');
  const user2 = message('u2', '用户二');
  const nextTurn = [user, host, user2];
  const agent = {
    status: 'idle',
    inbox: {
      nextStep: [],
      nextTurn,
      remove: (id: string) => {
        const index = nextTurn.findIndex((item) => (item as { id: string }).id === id);
        if (index < 0) return false;
        nextTurn.splice(index, 1);
        return true;
      },
    },
  };
  const { state } = stateWith(agent);
  const tally = clearUnclaimedQueue(state);
  assert.deepEqual(tally, { staged: 0, host: 2, claimed: 0, failed: 0, injected: 1 });
  assert.deepEqual(
    nextTurn.map((item) => (item as { id: string }).id),
    ['h1'],
    'the injected row is kept (and keeps its position)',
  );
});

test('an old human row without a source field is still clearable and resumable', () => {
  const legacy = { id: 'old1', content: [{ type: 'text', text: '无 source 的人类消息' }] };
  const { state, calls } = pauseHarness({ nextTurn: [legacy] });
  const resumed = resumeUnclaimedQueue(state, queueEditLogger);
  assert.equal(resumed.status, 'resent');
  assert.deepEqual(calls, ['followup:old1']);
  const { state: second } = pauseHarness({ nextTurn: [legacy] });
  assert.equal(clearUnclaimedQueue(second).host, 1);
});

test('a claim receipt is not projected for an injected identity', () => {
  const projection = new SubmissionQueueProjection();
  const agent = { status: 'running', inbox: { nextStep: [], nextTurn: [] } } as unknown as Agent;
  projection.register('h1', 'prompt', 'manual shell carrier');
  projection.noteClaim('h1', injected('h1', 'manual shell carrier'), Date.now());
  assert.deepEqual(projection.claimReceipts(), [], 'injected identities get no receipt row');
  assert.equal(projection.snapshot(agent, new SubmitLane()).length, 0);
  // A real user claim still produces one.
  projection.noteClaim('u1', message('u1', '用户一'), Date.now());
  assert.deepEqual(projection.claimReceipts().map((row) => row.id), ['u1']);
  assert.equal(isContextInjection(injected('h1', 'x')), true);
});


function stampedHarness(): {
  state: RuntimeState;
  events: CapturedEvent[];
  calls: string[];
  entries: { oldTurn: unknown[]; newTurn: unknown[] };
} {
  const oldTurn = [message('old1', '旧会话排队')];
  const newTurn = [message('new1', '新会话排队')];
  const calls: string[] = [];
  const makeAgent = (id: string, rows: unknown[]) => ({
    id,
    status: 'idle',
    session: { id },
    inbox: {
      nextStep: [],
      nextTurn: rows,
      remove: (messageIdValue: string) => {
        const index = rows.findIndex((item) => (item as { id: string }).id === messageIdValue);
        if (index < 0) return false;
        rows.splice(index, 1);
        return true;
      },
      append: () => undefined,
      splice: () => undefined,
    },
    followup: (item: unknown) => calls.push(`followup:${(item as { id: string }).id}`),
  });
  const newAgent = makeAgent('session-new', newTurn);
  const { state, events } = stateWith(newAgent);
  bindTestWindow(state, { handle: { agent: newAgent } as unknown as AgentHandle });
  state.deliveredWindow = { sessionId: 'session-new', generation: 1 };
  state.transitionCoordinator = {
    generation: 1,
    inProgress: false,
    restartBusy: false,
    capture: () => ({ generation: 1, identity: { agentRef: newAgent, sessionId: 'session-new' } }),
    accepts: () => true,
  } as never;
  return { state, events, calls, entries: { oldTurn, newTurn } };
}

test('a stale stamped clear never mutates the new session queue', () => {
  const { state, entries, events } = stampedHarness();
  handleAction({ get: () => undefined } as unknown as Context, {} as never, state, queueEditLogger, {
    type: 'queue-clear-unclaimed', sessionId: 'session-old', generation: 0,
  });
  assert.deepEqual(entries.newTurn.map((item) => (item as { id: string }).id), ['new1']);
  assert.ok(
    events.some((event) => event.kind === 'command_result'
      && (event.payload as { text?: string }).text === t('queue.stale_window')),
    'a stale action is refused visibly',
  );
});

test('a stamped clear from the CURRENT window still operates', () => {
  const { state, entries } = stampedHarness();
  handleAction({ get: () => undefined } as unknown as Context, {} as never, state, queueEditLogger, {
    type: 'queue-clear-unclaimed', sessionId: 'session-new', generation: 1,
  });
  assert.deepEqual(entries.newTurn, [], 'the current window can clear its queue');
});

test('a same-session older generation is refused, the current generation works', () => {
  const { state, entries } = stampedHarness();
  handleAction({ get: () => undefined } as unknown as Context, {} as never, state, queueEditLogger, {
    type: 'queue-clear-unclaimed', sessionId: 'session-new', generation: 0,
  });
  assert.deepEqual(entries.newTurn.map((item) => (item as { id: string }).id), ['new1'], 'old generation is frozen out');
  handleAction({ get: () => undefined } as unknown as Context, {} as never, state, queueEditLogger, {
    type: 'queue-resume-unclaimed', sessionId: 'session-new', generation: 1,
  });
  assert.deepEqual(entries.newTurn, [], 'the current stamp resumes for real');
});

test('a missing or partial stamp fails closed with a visible refusal', () => {
  const { state, entries, events } = stampedHarness();
  for (const action of [
    { type: 'queue-clear-unclaimed' },
    { type: 'queue-resume-unclaimed', sessionId: 'session-new' },
    { type: 'queue-clear-unclaimed', sessionId: 'session-new', generation: Number.NaN },
  ] as const) {
    handleAction({ get: () => undefined } as unknown as Context, {} as never, state, queueEditLogger, action as never);
  }
  assert.deepEqual(entries.newTurn.map((item) => (item as { id: string }).id), ['new1']);
  assert.equal(
    events.filter((event) => event.kind === 'command_result'
      && (event.payload as { text?: string }).text === t('queue.stale_window')).length,
    3,
    'every refusal is reported',
  );
});

test('a frozen transition refuses stamped actions even with a matching window', () => {
  const { state, entries } = stampedHarness();
  (state.transitionCoordinator as unknown as { inProgress: boolean }).inProgress = true;
  handleAction({ get: () => undefined } as unknown as Context, {} as never, state, queueEditLogger, {
    type: 'queue-clear-unclaimed', sessionId: 'session-new', generation: 1,
  });
  assert.deepEqual(entries.newTurn.map((item) => (item as { id: string }).id), ['new1']);
  (state.transitionCoordinator as unknown as { inProgress: boolean }).inProgress = false;
  (state as unknown as { inputStopped: boolean }).inputStopped = true;
  handleAction({ get: () => undefined } as unknown as Context, {} as never, state, queueEditLogger, {
    type: 'queue-clear-unclaimed', sessionId: 'session-new', generation: 1,
  });
  assert.deepEqual(entries.newTurn.map((item) => (item as { id: string }).id), ['new1']);
});
