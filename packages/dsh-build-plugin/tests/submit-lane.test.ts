/**
 * user-message submits are serialized through ONE
 * lane so `agent.followup` call order equals action order.
 *
 * - `SubmitLane` unit contract: FIFO serialization (a slow task delays the
 *   next), stale-task drop (disposed/stopped/replaced session), and a throwing
 *   task never wedges the lane.
 * - `handleAction` wiring: an image submit whose DSH admission is slow must
 *   NOT be overtaken by a later plain-text submit (the old detached promise
 *   let the later followup land first — the defect itself); two image submits
 *   keep chip order across admission latencies.
 */
import { test } from 'node:test';
import assert from 'node:assert/strict';
import type { Context, Logger } from '@deepseek-ai/cordis';
import type { AgentHandle } from '@deepseek-ai/dsh-agent';

import { handleAction } from '../src/index.js';
import { CommandBridge } from '../src/commands.js';
import { adoptLegacyWindow, bindTestWindow, clearTestWindow, windowOf } from './helpers/window.js';
import type { RuntimeState } from '../src/index.js';
import type { PresentationEvent } from '../src/types.js';
import { SubmitLane } from '../src/runtime/submit-lane.js';
import { AgentTransitionCoordinator } from '../src/runtime/agent-transition.js';
import type { AdmittedImageRefLike, AttachmentStoreLike } from '../src/attachments.js';

const REF_A: AdmittedImageRefLike = {
  attachmentId: 'sha256:aaa',
  mediaType: 'image/png',
  bytes: 70,
  width: 1,
  height: 1,
};
const REF_B: AdmittedImageRefLike = {
  attachmentId: 'sha256:bbb',
  mediaType: 'image/png',
  bytes: 71,
  width: 2,
  height: 2,
};

test('lane serializes tasks in enqueue order even when the first is slow', async () => {
  const lane = new SubmitLane();
  const events: string[] = [];
  const started = gateForTest();
  const release = gateForTest();
  lane.enqueue(
    () => true,
    async () => {
      started.resolve();
      await release.promise;
      events.push('slow');
    },
    () => assert.fail('no error expected'),
  );
  lane.enqueue(
    () => true,
    () => { events.push("fast"); },
    () => assert.fail('no error expected'),
  );
  await started.promise;
  release.resolve();
  await lane.whenIdle();
  assert.deepEqual(events, ['slow', 'fast'], 'the later task waits for the first');
});

test('lane waits for an async task before releasing the slot', async () => {
  const lane = new SubmitLane();
  const events: string[] = [];
  const started = gateForTest();
  const release = gateForTest();
  lane.enqueue(
    () => true,
    async () => {
      started.resolve();
      await release.promise;
      events.push('admitted');
    },
    () => assert.fail('no error expected'),
  );
  lane.enqueue(
    () => true,
    () => { events.push("next"); },
    () => assert.fail('no error expected'),
  );
  await started.promise;
  assert.deepEqual(events, [], 'the slot is held while the async task runs');
  release.resolve();
  await lane.whenIdle();
  assert.deepEqual(events, ['admitted', 'next']);
});

test('a task whose session is no longer live is dropped, not fired', async () => {
  const lane = new SubmitLane();
  let live = true;
  const fired: string[] = [];
  lane.enqueue(
    () => live,
    () => { fired.push("stale"); },
    () => assert.fail('no error expected'),
  );
  live = false;
  await lane.whenIdle();
  assert.deepEqual(fired, [], 'stale tasks never touch the agent');
});

test('a throwing task is reported and never wedges the lane', async () => {
  const lane = new SubmitLane();
  const errors: unknown[] = [];
  const fired: string[] = [];
  lane.enqueue(
    () => true,
    () => {
      throw new Error('admission blew up');
    },
    (error) => errors.push(error),
  );
  lane.enqueue(
    () => true,
    () => { fired.push("after"); },
    () => assert.fail('no error expected'),
  );
  await lane.whenIdle();
  assert.equal(errors.length, 1, 'the failure is reported');
  assert.deepEqual(fired, ['after'], 'the lane keeps going');
});


function stateWithAgent(agent: { followup: (message: unknown) => void }): RuntimeState {
  const state = {
    disposed: false,
    activeSessionId: null,
    inputStopped: false,
    resyncRequested: false,
    sessions: null,
    session: null,
    handle: { agent } as unknown as AgentHandle,
    native: null,
    batcher: null,
    disposeListener: null,
    disposeVisibilityWatch: null,
    approvalAnswerer: null,
    questionBridge: null,
    commandBridge: null,
    disposeCommands: null,
    configStore: null,
    displayEffective: null,
    statusEffective: null,
      languageEffective: null,
      startupModeEffective: null,
      sessionStartupEffective: null,
      jobOutputThrottleEffective: null,
      settingsScope: 'user',
      settingsRevision: 0,
      resumePickerRevision: 0,
      resumePickerFrameRevision: 0,
      resumePickerWatch: null,
      resumeSearch: null,
      lastScreenMode: null,
    thinkingDefault: 'auto',
    thinkingRevision: 0,
    thinkingSetting: null,
    recomputeConfigs: null,
    restartBusy: false,
    inputLockRequestId: null,
    tuiReady: false,
    // current 已设定为图片能力模型，避免图片提交命中 capability 预检
    // （fixture 验证 lane 顺序，不验证能力路由；见 llmStub）。
    modelSelectionRef: { current: { provider: 'test-llm', model: 'test-image-model' }, assembled: undefined },
    modelCatalogRevision: 0,
    permissionCatalogRevision: 0,
    lastSeq: -1,
    snapshotBuilder: null,
    disposeSnapshotTimer: null,
    transitionCoordinator: new AgentTransitionCoordinator(),
    deliveredWindow: null,
    workSurfaces: null,
  } as unknown as RuntimeState;
  adoptLegacyWindow(state);
  return state;
}

function loggerStub(): Logger {
  const stub = { info: () => {}, warn: () => {}, error: () => {}, debug: () => {} };
  return stub as unknown as Logger;
}

function slowStore() {
  const started = gateForTest();
  const release = gateForTest();
  return {
    started: started.promise,
    release: release.resolve,
    saveImages: async () => {
      started.resolve();
      await release.promise;
      return [REF_A];
    },
  };
}

/** 图片能力预检所用的 llm repo（fixture 声明 image-capable）。 */
const llmStub = {
  resolveModelInfo: async () => ({ inputModalities: ['text', 'image'] }),
};

test('a slow image admission is never overtaken by a later text submit', async () => {
  const followups: unknown[] = [];
  const agent = { followup: (message: unknown) => followups.push(message) };
  const state = stateWithAgent(agent);
  const store = slowStore();
  const ctx = {
    get: (key: string): unknown =>
      key === 'attachments' ? store : key === 'llm' ? llmStub : undefined,
  } as unknown as Context;

  const config = {} as Parameters<typeof handleAction>[1];
  handleAction(ctx, config, state, loggerStub(), {
    type: 'submit',
    submissionId: 'image-first', attempt: 1,
    text: '[Image #1] 看看这张图',
    images: [{ mediaType: 'image/png', data: 'aGk=' }],
  });
  // The text submit arrives BEFORE admission finished: without the lane it
  // would call followup first (DSH queues followups in call order).
  handleAction(ctx, config, state, loggerStub(), {
    type: 'submit',
    text: '第二个问题',
  });
  await store.started;
  assert.equal(followups.length, 0);
  store.release();
  await windowOf(state)!.submitLane.whenIdle();

  assert.equal(followups.length, 2, `both messages submitted: ${followups.length}`);
  const first = followups[0] as { content: unknown[] };
  const second = followups[1] as { content: unknown[] };
  assert.equal(
    (first.content?.filter((block) => (block as { type?: string })?.type === 'image').length ?? 0),
    1,
    'the image message lands FIRST, in action order',
  );
  assert.deepEqual(second.content, [{ type: 'text', text: '第二个问题' }]);
});

test('image submits keep chip order across admission latencies', async () => {
  const followups: unknown[] = [];
  const agent = { followup: (message: unknown) => followups.push(message) };
  const state = stateWithAgent(agent);
  const firstAdmission = slowStore();
  let admitCalls = 0;
  const store: AttachmentStoreLike = {
    saveImages: async () => {
      admitCalls += 1;
      return admitCalls === 1 ? firstAdmission.saveImages() : [REF_B];
    },
  };
  const ctx = {
    get: (key: string): unknown => (key === 'attachments' ? store : key === 'llm' ? llmStub : undefined),
  } as unknown as Context;
  const config = {} as Parameters<typeof handleAction>[1];

  handleAction(ctx, config, state, loggerStub(), {
    type: 'submit',
    submissionId: 'image-a', attempt: 1,
    text: '[Image #1] 第一张',
    images: [{ mediaType: 'image/png', data: 'QQ==' }],
  });
  handleAction(ctx, config, state, loggerStub(), {
    type: 'submit',
    submissionId: 'image-b', attempt: 1,
    text: '[Image #1] 第二张',
    images: [{ mediaType: 'image/jpeg', data: 'Qg==' }],
  });
  await firstAdmission.started;
  assert.equal(admitCalls, 1);
  firstAdmission.release();
  await windowOf(state)!.submitLane.whenIdle();

  assert.equal(followups.length, 2);
  const first = followups[0] as { content: unknown[] };
  const second = followups[1] as { content: unknown[] };
  const firstRef = (first.content?.[0] as { attachment?: AdmittedImageRefLike })?.attachment;
  const secondRef = (second.content?.[0] as { attachment?: AdmittedImageRefLike })?.attachment;
  assert.equal(firstRef?.attachmentId, 'sha256:aaa', 'the first chip keeps its slot');
  assert.equal(secondRef?.attachmentId, 'sha256:bbb', 'the second chip keeps its slot');
});

test('submits after teardown are dropped instead of firing at a stale agent', async () => {
  const followups: unknown[] = [];
  const agent = { followup: (message: unknown) => followups.push(message) };
  const state = stateWithAgent(agent);
  const ctx = {
    get: (): unknown => undefined,
  } as unknown as Context;
  const config = {} as Parameters<typeof handleAction>[1];

  const lane = windowOf(state)!.submitLane;
  state.disposed = true;
  handleAction(ctx, config, state, loggerStub(), {
    type: 'submit',
    text: '晚期消息',
  });
  await lane.whenIdle();
  assert.deepEqual(followups, [], 'a disposed session never submits');
});

test('teardown during admission drops the submit instead of firing at a stale agent', async () => {
  // The race: `live` is checked when the lane slot starts, but admission
  // is async — teardown (dispose/cancel/whenIdle/flush) can happen WHILE the
  // admission is in flight. Without the delivery-time re-check the followup
  // still fires and starts a new turn after teardown.
  const followups: unknown[] = [];
  const agent = { followup: (message: unknown) => followups.push(message) };
  const state = stateWithAgent(agent);
  const lane = windowOf(state)!.submitLane;
  const store = slowStore();
  const ctx = {
    get: (key: string): unknown => key === 'attachments' ? store : key === 'llm' ? llmStub : undefined,
  } as unknown as Context;
  const config = {} as Parameters<typeof handleAction>[1];

  handleAction(ctx, config, state, loggerStub(), {
    type: 'submit',
    submissionId: 'image-teardown', attempt: 1,
    text: '[Image #1] 看图',
    images: [{ mediaType: 'image/png', data: 'aGk=' }],
  });
  await store.started;
  state.disposed = true;
  store.release();
  await lane.whenIdle();

  assert.deepEqual(followups, [], 'no followup may fire after teardown');
});


test('onDrop is called exactly once when the task is dropped', async () => {
  const lane = new SubmitLane();
  let live = false;
  const drops: number[] = [];
  lane.enqueue(
    () => live,
    () => { assert.fail('task should not fire'); },
    () => assert.fail('no error expected'),
    () => { drops.push(Date.now()); },
  );
  await lane.whenIdle();
  assert.equal(drops.length, 1, 'onDrop called exactly once');
});

test('onDrop is NOT called when the task runs normally', async () => {
  const lane = new SubmitLane();
  const drops: number[] = [];
  lane.enqueue(
    () => true,
    () => { /* runs fine */ },
    () => assert.fail('no error expected'),
    () => { drops.push(Date.now()); },
  );
  await lane.whenIdle();
  assert.equal(drops.length, 0, 'onDrop not called for a live task');
});

test('onDrop does not block subsequent tasks', async () => {
  const lane = new SubmitLane();
  let live = false;
  const events: string[] = [];
  lane.enqueue(
    () => live,
    () => { events.push('dropped-task'); },
    () => assert.fail('no error expected'),
    () => { events.push('drop'); },
  );
  lane.enqueue(
    () => true,
    () => { events.push('next'); },
    () => assert.fail('no error expected'),
  );
  await lane.whenIdle();
  assert.deepEqual(events, ['drop', 'next'], 'the lane keeps flowing after a drop');
});

test('onDrop is optional: 3-arg enqueue still works', async () => {
  const lane = new SubmitLane();
  const events: string[] = [];
  lane.enqueue(
    () => true,
    () => { events.push('three-arg'); },
    () => assert.fail('no error expected'),
  );
  await lane.whenIdle();
  assert.deepEqual(events, ['three-arg']);
});

test('tracked onSettled runs once after removal for success, drop and error', async () => {
  for (const outcome of ['success', 'drop', 'error'] as const) {
    const lane = new SubmitLane();
    const snapshots: string[][] = [];
    let settled = 0;
    lane.enqueue(
      () => outcome !== 'drop',
      () => {
        if (outcome === 'error') throw new Error('expected');
      },
      (error) => {
        if (outcome !== 'error') assert.fail(String(error));
      },
      () => {
        if (outcome !== 'drop') assert.fail('unexpected drop');
      },
      {
        id: outcome,
        onChange: () => snapshots.push(lane.snapshot().map((item) => item.id)),
        onSettled: () => {
          settled += 1;
          assert.deepEqual(lane.snapshot(), [], 'item leaves the snapshot before onSettled');
        },
      },
    );
    await lane.whenIdle();
    assert.equal(settled, 1, `${outcome} settles exactly once`);
    assert.deepEqual(snapshots.at(-1), [], `${outcome} publishes final removal`);
  }
});

test('a queued image dropped by an input freeze gets one source rejection before idle', async () => {
  const followups: unknown[] = [];
  const agent = { followup: (message: unknown) => followups.push(message) };
  const state = stateWithAgent(agent);
  const events: PresentationEvent[] = [];
  state.native = { pushEvents: (batch: PresentationEvent[]) => events.push(...batch) } as never;
  state.tuiReady = true;

  // Hold the lane exactly like a first submit still admitting; the image task
  // queued behind it is what a fork/rewind freeze can strand.
  let release!: () => void;
  const held = new Promise<void>((resolve) => { release = resolve; });
  windowOf(state)!.submitLane.enqueue(() => true, () => held, () => assert.fail('no error expected'));

  const ctx = {
    get: (key: string): unknown => (key === 'llm' ? llmStub : undefined),
  } as unknown as Context;
  const config = {} as Parameters<typeof handleAction>[1];
  handleAction(ctx, config, state, loggerStub(), {
    type: 'submit',
    text: '[Image #1] 冻结前排队的图片',
    images: [{ mediaType: 'image/png', data: 'aGk=' }],
    attempt: 1, submissionId: 'img-fork-freeze-queued',
  });
  // `freezeInput` sets inputStopped before it awaits `submitLane.whenIdle()`.
  state.inputStopped = true;
  release();
  await windowOf(state)!.submitLane.whenIdle();

  assert.deepEqual(followups, [], 'the dropped image never admits or follows up');
  const rejected = events.filter((event) => event.kind === 'image-submit-rejected');
  assert.equal(rejected.length, 1, 'exactly one rejection receipt');
  const payload = rejected[0]!.payload as { submissionId: string; reason?: string; history?: boolean };
  assert.equal(payload.submissionId, 'img-fork-freeze-queued', 'exact submission id');
  assert.ok((payload.reason ?? '').length > 0, 'a visible reason is carried');
  assert.equal(payload.history, undefined, 'an ordinary image submit is not history-eligible');
  assert.deepEqual(windowOf(state)!.submitLane.snapshot(), [], 'tracking drains after the receipt');
  assert.equal(
    events.filter((event) => event.kind === 'submission_queue').length > 0,
    true,
    'queue projection still publishes its drained snapshot',
  );
});


test('staged prompt text edits stay in place and only before handoff', async () => {
  const lane = new SubmitLane();
  let releaseBlocker!: () => void;
  const blocker = new Promise<void>((resolve) => { releaseBlocker = resolve; });
  lane.enqueue(() => true, () => blocker, () => {});
  let edited = '';
  lane.enqueue(
    () => true,
    () => {},
    () => assert.fail('no error expected'),
    undefined,
    {
      id: 'p1',
      text: '原始',
      onTextEdit: (text) => { edited = text; },
    },
  );
  lane.enqueue(
    () => true,
    () => {},
    () => assert.fail('no error expected'),
    undefined,
    { id: 'p2', text: '第二条' },
  );

  assert.deepEqual(lane.snapshot().map((item) => `${item.id}:${item.text}`), [
    'p1:原始',
    'p2:第二条',
  ]);
  assert.equal(lane.editText('p1', '已编辑'), true);
  assert.equal(edited, '已编辑', 'the task closure receives the live draft');
  assert.equal(lane.textOf('p1'), '已编辑');
  assert.deepEqual(
    lane.snapshot().map((item) => `${item.id}:${item.text}`),
    ['p1:已编辑', 'p2:第二条'],
    'the FIFO position does not move',
  );
  assert.equal(lane.editText('missing', 'x'), false);
  assert.equal(lane.editText('p2', ''), true, 'empty text is the caller\'s gate');
  assert.equal(lane.textOf('p2'), '');

  // A started task no longer accepts in-place text edits.
  releaseBlocker();
  await lane.whenIdle();
  assert.equal(lane.textOf('p1'), undefined);
  assert.equal(lane.editText('p1', 'too late'), false);
});

test('the submit lane preserves expanded quote lines and literal labels exactly once', async () => {
  const messages: unknown[] = [];
  const state = stateWithAgent({ followup: (message: unknown) => messages.push(message) });
  const text = 'L\n\n> a\n>   b\n> \n> \n> c\n\nR[@1][引用 a]';
  handleAction({} as Context, { batchDelayMs: 0 }, state, loggerStub(), { type: 'submit', text });
  await new Promise<void>(resolve => setImmediate(resolve));
  assert.equal(messages.length, 1);
  const [message] = messages;
  assert.ok(message && typeof message === 'object' && 'content' in message);
  assert.deepEqual(message.content, [{ type: 'text', text }]);
});

test('停止前的慢图片和文字按原顺序静默入队，旧插话退回确认，新发才唤醒', async () => {
  const calls: string[] = [];
  const events: PresentationEvent[] = [];
  const agent = {
    id: 'session-test', status: 'running', inbox: { nextStep: [], nextTurn: [] },
    cancel() { calls.push('stop'); this.status = 'idle'; },
    send(message: { content: { type: string }[] }, target: string, wake: boolean) {
      calls.push([message.content[0]?.type, target, wake].join('/'));
    },
    steer() { calls.push('steer'); },
    followup() { calls.push('followup'); },
  };
  const state = stateWithAgent(agent);
  state.tuiReady = true;
  state.native = { pushEvents: (batch: PresentationEvent[]) => events.push(...batch), dispose() {}, startTui() {} };
  let release!: () => void;
  let start!: () => void;
  const started = new Promise<void>(resolve => { start = resolve; });
  const gate = new Promise<void>(resolve => { release = resolve; });
  const attachments = { saveImages: async () => { start(); await gate; return [REF_A]; } };
  const commands = { list: () => [{ name: 'steer', description: '' }] };
  const unused = () => assert.fail('unexpected picker');
  windowOf(state)!.commandBridge = new CommandBridge(() => {}, () => {}, {
    canSteer: true, displayPickerEvent: unused, statusPickerEvent: unused, screenModeEvent: unused,
    expandEvent: unused, rewindPickerEvent: unused, modelPickerEvent: unused, permissionPickerEvent: unused,
  });
  const ctx = { get: (name: string) => name === 'attachments' ? attachments
    : name === 'llm' ? llmStub : name === 'commands' ? commands : undefined } as unknown as Context;
  const send = (action: Parameters<typeof handleAction>[4]) =>
    handleAction(ctx, {} as Parameters<typeof handleAction>[1], state, loggerStub(), action);
  send({ type: 'submit', text: '[Image #1] first', attempt: 1, submissionId: 'one',
    images: [{ mediaType: 'image/png', data: 'aGk=' }] });
  await started;
  send({ type: 'submit', text: 'second', attempt: 1, submissionId: 'two' });
  send({ type: 'submit', text: 'direction', scope: 'steer', attempt: 1, submissionId: 'three' });
  send({ type: 'command-submit', line: '/steer direction', attempt: 1, submissionId: 'four' });
  await new Promise<void>(resolve => setImmediate(resolve));
  assert.ok(!events.some(e => e.kind === 'submission-receipt'));
  send({ type: 'cancel' });
  release();
  await windowOf(state)!.submitLane.whenIdle();
  assert.deepEqual(calls, ['stop', 'image/next-turn/false', 'text/next-turn/false']);
  for (const id of ['three', 'four']) {
    const receipts = events.filter(e => e.kind === 'submission-receipt')
      .map(e => e.payload as { submissionId: string; acceptance: string; restore: boolean })
      .filter(receipt => receipt.submissionId === id);
    assert.equal(receipts.length, 1);
    assert.equal(receipts[0]!.acceptance, 'not-accepted');
    assert.equal(receipts[0]!.restore, true);
  }
  send({ type: 'submit', text: 'new' });
  await windowOf(state)!.submitLane.whenIdle();
  assert.equal(calls.at(-1), 'followup');
  // A retry of the refused command joins the tail, even if another turn
  // started while its owner was editing the row.
  agent.status = 'running';
  const beforeRetry = calls.length;
  send({ type: 'command-submit', line: '/steer direction', attempt: 2, submissionId: 'four' });
  await new Promise<void>(resolve => setImmediate(resolve));
  await windowOf(state)!.submitLane.whenIdle();
  assert.deepEqual(calls.slice(beforeRetry), ['followup']);
  assert.partialDeepStrictEqual(events.filter(e => e.kind === 'submission-receipt').at(-1)?.payload,
    { submissionId: 'four', attempt: 2, acceptance: 'accepted' });
});

function gateForTest() {
  let resolve!: () => void;
  const promise = new Promise<void>(done => { resolve = done; });
  return { promise, resolve };
}

for (const next of ['continue', 'new message', 'external turn'] as const) {
  test('a wake requested during slow image preparation rechecks the queue after ' + next, async () => {
    const store = gateForTest();
    const started = gateForTest();
    const calls: string[] = [];
    const inbox: unknown[] = [];
    const agent = {
      id: 'session-test', status: 'running', inbox: { nextStep: [], nextTurn: inbox },
      cancel() { this.status = 'idle'; },
      send(message: { content: { type: string }[] }, position: string, wake: boolean) {
        calls.push([message.content[0]?.type, position, wake].join('/'));
        inbox.push(message);
      },
      steer() { assert.fail('a stop expired this steer'); },
      wake() { calls.push('wake'); this.status = 'running'; },
      followup(message: unknown) { calls.push('followup'); inbox.push(message); this.status = 'running'; },
    };
    const state = stateWithAgent(agent);
    const entry = windowOf(state)!;
    state.deliveredWindow = { sessionId: entry.sessionId, instance: entry.instance, generation: 0 };
    state.tuiReady = true;
    const events: PresentationEvent[] = [];
    state.native = { pushEvents: batch => events.push(...batch), dispose() {}, startTui() {} };
    const attachments = { saveImages: async () => {
      started.resolve();
      await store.promise;
      return [REF_A];
    } };
    const ctx = { get: (name: string) => name === 'attachments' ? attachments
      : name === 'llm' ? llmStub : undefined } as unknown as Context;
    const act = (action: Parameters<typeof handleAction>[4]) =>
      handleAction(ctx, { batchDelayMs: 0 }, state, loggerStub(), action);

    act({ type: 'submit', text: '[Image #1] B', attempt: 1, submissionId: 'image',
      images: [{ mediaType: 'image/png', data: 'aGk=' }] });
    await started.promise;
    act({ type: 'submit', text: 'C', attempt: 1, submissionId: 'prompt' });
    act({ type: 'submit', scope: 'steer', text: 'old steer', attempt: 1, submissionId: 'expired' });
    act({ type: 'cancel' });
    const resume = { type: 'queue-resume-unclaimed', sessionId: entry.sessionId, generation: 0 } as const;
    act(resume);
    act(resume);
    assert.equal(calls.length, 0);
    assert.partialDeepStrictEqual(events.filter(e => e.kind === 'submission_queue').at(-1)?.payload,
      { activity: 'stopped', wake: 'pending' });
    if (next === 'new message') act({ type: 'submit', text: 'D', attempt: 1, submissionId: 'fresh' });
    if (next === 'external turn') {
      agent.status = 'running';
      windowOf(state)!.submitLane.turnStarted(entry.handle.agent);
    }
    store.resolve();
    await windowOf(state)!.submitLane.whenIdle();
    await new Promise<void>(resolve => setImmediate(resolve));
    const extra = next === 'continue' ? ['wake'] : next === 'new message' ? ['followup'] : [];
    assert.deepEqual(calls, ['image/next-turn/false', 'text/next-turn/false', ...extra]);
    assert.equal(inbox.length, next === 'new message' ? 3 : 2);
    assert.ok(events.some(e => e.kind === 'submission-receipt'
      && (e.payload as { submissionId: string }).submissionId === 'expired'
      && (e.payload as { acceptance: string }).acceptance === 'not-accepted'));
  });
}

for (const change of ['session', 'generation', 'instance', 'model', 'applied-model-revision', 'cancel'] as const) {
  test('late image capability results cannot save or send after ' + change, async () => {
    const calls: string[] = [];
    const state = stateWithAgent({ followup() { calls.push('sent'); } });
    const entry = windowOf(state)!;
    const { sessionId, instance } = entry;
    state.deliveredWindow = { sessionId, instance, generation: 1 };
    const gate = gateForTest();
    const started = gateForTest();
    const attachments = { saveImages: async () => { calls.push('saved'); return [REF_A]; } };
    const llm = { resolveModelInfo: async () => {
      started.resolve();
      await gate.promise;
      return { inputModalities: ['text', 'image'] };
    } };
    const ctx = { get: (key: string) => key === 'attachments' ? attachments : key === 'llm' ? llm : undefined } as unknown as Context;
    handleAction(ctx, { batchDelayMs: 1 }, state, loggerStub(), {
      type: 'submit', submissionId: 'image', attempt: 1, text: '[Image #1] caption',
      images: [{ mediaType: 'image/png', data: 'aGk=' }],
    });
    await started.promise;
    if (change === 'generation') state.deliveredWindow = { ...state.deliveredWindow, generation: 2 };
    if (change === 'instance' || change === 'session') {
      clearTestWindow(state);
      bindTestWindow(state, { sessionId: change === 'session' ? 'different' : sessionId, handle: entry.handle });
    }
    if (change === 'model') entry.handle.agent.model.select({ provider: 'test-llm', model: 'other' });
    if (change === 'applied-model-revision') entry.modelSelectionAppliedIntent = 3;
    if (change === 'cancel') {
      assert.equal(windowOf(state)!.submitLane.snapshot()[0]?.cancellable, true);
      assert.equal(windowOf(state)!.submitLane.cancel('image'), true);
      assert.equal(windowOf(state)!.submitLane.cancel('image'), false);
    }
    gate.resolve();
    await entry.submitLane.whenIdle();
    assert.deepEqual(calls, []);
    assert.equal(entry.submissions.hasSettled('image', 1), true);
    assert.equal(entry.submissions.lookup('image')?.result?.acceptance, 'not-accepted');
    if (windowOf(state) !== entry) assert.equal(windowOf(state)!.submissions.lookup('image'), undefined);
  });
}

test('an admitted image and an edited followup stay with the original driver while a second window runs', async () => {
  const seen: string[] = [];
  const gate = gateForTest();
  const started = gateForTest();
  const state = stateWithAgent({
    followup(message: unknown) {
      const { content } = message as { content: { type: string; text?: string }[] };
      seen.push('A:' + content.map(block => block.text ?? block.type).join('/'));
    },
  });
  const origin = windowOf(state)!;
  state.deliveredWindow = { sessionId: origin.sessionId, instance: origin.instance, generation: 0 };
  const events: PresentationEvent[] = [];
  state.native = { pushEvents: batch => events.push(...batch), dispose() {}, startTui() {} };
  state.tuiReady = true;
  const attachments = { saveImages: async () => {
    started.resolve();
    await gate.promise;
    return [REF_A];
  } };
  const ctx = { get: (key: string) => key === 'attachments' ? attachments : key === 'llm' ? llmStub : undefined } as unknown as Context;
  const submit = (text: string, image = false) => handleAction(ctx, { batchDelayMs: 1 }, state, loggerStub(), {
    type: 'submit', text, submissionId: text, attempt: 1,
    ...(image ? { images: [{ mediaType: 'image/png', data: 'aGk=' }] } : {}),
  });
  submit('slow', true);
  await started.promise;
  submit('original');
  const row = origin.submitLane.snapshot()[1]!;
  assert.equal(origin.submitLane.editText(row.id, 'changed'), true);
  const next = bindTestWindow(state, { sessionId: 'B', handle: {
    agent: { session: { id: 'B' }, followup() { seen.push('B'); } },
  } })!;
  state.deliveredWindow = { sessionId: 'B', instance: next.instance, generation: 1 };
  events.length = 0;
  submit('local');
  await next.submitLane.whenIdle();
  assert.deepEqual(seen, ['B']);
  assert.deepEqual(next.queueProjection.snapshot(next.handle.agent, next.submitLane), []);
  assert.equal(next.submitLane.cancel(row.id), false);
  gate.resolve();
  await origin.submitLane.whenIdle();
  assert.deepEqual(seen, ['B', 'A:image/slow', 'A:changed']);
  assert.ok(events.every(e => e.sessionId === 'B'));
  assert.equal(origin.submissions.deferred.size, 2);
  assert.equal(next.submissions.deferred.size, 0);
});

test('cancellation during save suppresses B alone, disarms before handoff, and lets C run', async () => {
  const gate = gateForTest();
  const started = gateForTest();
  const seen: string[] = [];
  const state = stateWithAgent({ followup(message) {
    seen.push((message as { content: { text: string }[] }).content.at(-1)!.text);
    assert.equal(windowOf(state)!.submitLane.cancel('D'), false, 'the host already owns D');
  } });
  const store = { saveImages: async () => { started.resolve(); await gate.promise; return [REF_A]; } };
  const ctx = { get: (key: string) => key === 'attachments' ? store : key === 'llm' ? llmStub : undefined } as unknown as Context;
  const send = (id: string) => handleAction(ctx, { batchDelayMs: 1 }, state, loggerStub(), {
    type: 'submit', text: id, submissionId: id, attempt: 1,
    ...(id === 'C' ? {} : { images: [{ mediaType: 'image/png', data: 'aGk=' }] }),
  });
  send('B');
  await started.promise;
  send('C');
  assert.equal(windowOf(state)!.submitLane.cancel('B'), true);
  gate.resolve();
  await windowOf(state)!.submitLane.whenIdle();
  send('D');
  await windowOf(state)!.submitLane.whenIdle();
  assert.deepEqual(seen, ['C', 'D']);
  assert.equal(windowOf(state)!.submissions.lookup('B')?.result?.restore, false);
});
