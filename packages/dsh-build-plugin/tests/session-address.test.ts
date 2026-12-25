import { updateWorkspaceSection } from '../src/config/workspace.js';
/**
 * 展示事件按会话寻址 + 按会话投递记账。
 *
 * 依据：N 合同 1（逐回合展示事件流按会话寻址）+ 合同 2（投递水位按会话
 * 记账）的机制半；行为级双会话交叉流归。
 *
 * 钉面（编号对应规格 点）：
 * 1（envelope 盖址）：投影出口（project/fold/stream frame/延迟更新）、
 *   control 出口（pushControlNew / pushCommandResult / pushConfigs）、
 *   session_reset/chat_start 构建器、status_snapshot lane、live 监听、
 *   stream watch、resync、replay 批 —— 逐发射面断言；
 * 2（缺省语义）：无址 projector / 无绑定会话出口 → 事件无址
 *   （两侧按当前会话处理，兼容窗口）；
 * 3（按会话水位隔离，TS 半）：水位表两会话独立推进 + max 语义
 *   （Rust 半在 bridge.rs 单测）；
 * 5（guard 记账键 + 清账无泄漏）：切换全序后源会话账目被清、
 *   目标会话入账；deliveryToken/deliveryAllowed 语义等价由
 *   generation-guard.test.ts 既有全绿背书；
 * 7（payload 带址与 envelope 带址同值）：两个构建器单一事实。
 */
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import type { Context, Logger } from '@deepseek-ai/cordis';

import { AgentTransitionCoordinator } from '../src/runtime/agent-transition.js';
import { EventBatcher } from '../src/batcher.js';
import { composeRuntimeCallbacks, switchIntoSession } from '../src/index.js';
import { enterChat } from '../src/lifecycle.js';
import { PresentationProjector } from '../src/projection.js';
import {
  chatStartEvent,
  pushControlNew,
  sessionResetEvent,
} from '../src/runtime/session-startup.js';
import { advanceSessionWatermark, clearSessionWatermark, sessionWatermark } from '../src/runtime/state.js';
import { pushCommandResult } from '../src/lifecycle.js';
import { SubmitLane } from '../src/runtime/submit-lane.js';
import { SubmissionQueueProjection } from '../src/runtime/submission-queue.js';
import { withSessionAddress, RESYNC_CONTROL_SEQ } from '../src/types.js';
import type { NativeBinding, PresentationEvent } from '../src/types.js';
import type { RuntimeState } from '../src/index.js';
import type { AgentHandle } from '@deepseek-ai/dsh-agent';
import { testAgentModel, adoptLegacyWindow, bindTestWindow, windowOf } from './helpers/window.js';

const loggerStub = (): Logger =>
  ({ info: () => {}, warn: () => {}, error: () => {}, debug: () => {} }) as unknown as Logger;

/** Minimal lossless-JSON SessionEvent fixture（host 类型面按 never 跨越 —— 同 r5-envelope idiom）。 */
function sessionEvent(e: unknown): never {
  return e as never;
}


test('withSessionAddress：无址盖章；已带址不覆盖（单一事实）；无址会话不盖章', () => {
  const bare: PresentationEvent = { seq: 1, kind: 'user_message', payload: { content: 'x' } };
  const stamped = withSessionAddress(bare, 'session-1');
  assert.equal(stamped.sessionId, 'session-1');
  assert.equal(bare.sessionId, undefined, 'input event never mutated');

  const reset = sessionResetEvent('payload-session', 1);
  assert.equal(withSessionAddress(reset, 'other-session').sessionId, 'payload-session',
    'already-addressed envelope keeps its own stamp (acceptance 7: single fact)');

  assert.equal(withSessionAddress(bare, undefined).sessionId, undefined,
    'no bound session → no stamp (compat default: both sides treat as current)');
});


test('PresentationProjector(addr)：project/fold/stream-frame 出口盖当前会话址', () => {
  const addressed = new PresentationProjector('session-1');
  const userEvent = sessionEvent({ seq: 1, type: 'user/message', data: { content: [{ type: 'text', text: 'hi' }] } });
  assert.equal(addressed.project(userEvent).sessionId, 'session-1');

  const folded = addressed.fold([
    sessionEvent({ seq: 1, type: 'user/message', data: { content: [{ type: 'text', text: 'a' }] } }),
    sessionEvent({ seq: 2, type: 'assistant/message', data: { message: { content: [{ type: 'text', text: 'b' }] } } }),
  ]);
  assert.ok(folded.length >= 2);
  for (const event of folded) assert.equal(event.sessionId, 'session-1', 'every folded exit stamped');

  // Assistant-stream frame（transient delta 面）。
  assert.equal(addressed.projectAssistantStreamFrame({ type: 'start', turn: 1, step: 1 }, 2), null);
  const frame = addressed.projectAssistantStreamFrame(
    { type: 'chunk', chunk: { type: 'text-delta', index: 0, text: 'hello' } },
    2,
  );
  assert.ok(frame);
  assert.equal(frame!.sessionId, 'session-1');
  assert.equal(frame!.transient, true);
});

test('PresentationProjector(addr)：image/offload 的延迟 user_message_update 也盖址', () => {
  const addressed = new PresentationProjector('session-1');
  const imageContent = [
    { type: 'text', text: '看图' },
    { type: 'image' },
  ];
  addressed.project(sessionEvent({ seq: 1, type: 'user/message', data: { content: imageContent } }));
  const offload = addressed.project(
    sessionEvent({
      seq: 2,
      type: 'image/offload',
      data: { targets: [{ seq: 1, imageIndexes: [0] }] },
    }),
  );
  assert.equal(offload.sessionId, 'session-1');
  const deferred = addressed.drainDeferredUserUpdates();
  assert.equal(deferred.length, 1, 'live path queues the marked-text update');
  assert.equal(deferred[0]!.kind, 'user_message_update');
  assert.equal(deferred[0]!.sessionId, 'session-1', 'deferred control exit stamped too');
});

test('验收 2 缺省语义：无址 projector 产出无址事件（旧行为不变，兼容窗口）', () => {
  const legacy = new PresentationProjector();
  const projected = legacy.project(
    sessionEvent({ seq: 1, type: 'user/message', data: { content: [{ type: 'text', text: 'hi' }] } }),
  );
  assert.equal('sessionId' in projected, false, 'legacy projector emits unaddressed events');
});


test('验收 7：sessionResetEvent / chatStartEvent envelope 址与 payload.sessionId 单一事实', () => {
  const reset = sessionResetEvent('session-abc', 42, { sessionSwitch: true });
  assert.equal(reset.sessionId, 'session-abc');
  assert.equal((reset.payload as { sessionId: string }).sessionId, 'session-abc');

  const chatStart = chatStartEvent('session-xyz', '/tmp/w');
  assert.equal(chatStart.sessionId, 'session-xyz');
  assert.equal((chatStart.payload as { sessionId: string }).sessionId, 'session-xyz');
});


function controlHarness(options?: { sessionId?: string }): {
  state: RuntimeState;
  pushed: PresentationEvent[];
} {
  const pushed: PresentationEvent[] = [];
  const native: NativeBinding = {
    startTui: () => {},
    pushEvents: (batch) => {
      pushed.push(...batch);
    },
    dispose: () => {},
  };
  const session =
    options?.sessionId === undefined
      ? null
      : ({ id: options.sessionId } as RuntimeState['session']);
  const state = {
    disposed: false,
    inputStopped: false,
    resyncRequested: false,
    sessions: null,
    session,
    handle: null,
    native,
    batcher: null,
    tuiReady: true,
    lastSeq: -1,
    inputLockRequestId: null,
    modelSelectionRef: { current: undefined, assembled: undefined },
    modelCatalogRevision: 0,
    permissionCatalogRevision: 0,
    transitionCoordinator: new AgentTransitionCoordinator(),
    submitLane: new SubmitLane(),
    queueProjection: new SubmissionQueueProjection(),
    fileReferenceQuery: null,
    thinkingCollapsed: true,
    restartBusy: false,
  } as unknown as RuntimeState;
  adoptLegacyWindow(state);
  return { state, pushed };
}

test('验收 1：pushControlNew 出口盖当前会话址；无绑定会话不盖章（缺省语义）', () => {
  const bound = controlHarness({ sessionId: 'session-1' });
  pushControlNew(bound.state, {
    seq: RESYNC_CONTROL_SEQ,
    kind: 'command_result',
    payload: { text: 'ok' },
    control: true,
  });
  assert.equal(bound.pushed[0]!.sessionId, 'session-1');

  const unbound = controlHarness();
  pushControlNew(unbound.state, {
    seq: RESYNC_CONTROL_SEQ,
    kind: 'command_result',
    payload: { text: 'boot' },
    control: true,
  });
  assert.equal('sessionId' in unbound.pushed[0]!, false, 'boot phase emits unaddressed control');
});

test('验收 1：pushCommandResult 出口盖当前会话址', () => {
  const { state, pushed } = controlHarness({ sessionId: 'session-9' });
  pushCommandResult(state, '已切换', 'success');
  assert.equal(pushed[0]!.kind, 'command_result');
  assert.equal(pushed[0]!.sessionId, 'session-9');
  assert.equal((pushed[0]!.payload as { text: string }).text, '已切换');
});


test('验收 3（TS 半）：两会话水位独立推进；A 的账目永不参与 B 的 duplicate 判定', () => {
  const state = { lastSeq: -1 } as RuntimeState;
  adoptLegacyWindow(state);
  // 缺省：无账按 -1 折（与旧单字段初始值同语义）。
  assert.equal(sessionWatermark(state, 'session-A'), -1);
  assert.equal(sessionWatermark(state, 'session-B'), -1);

  advanceSessionWatermark(state, 'session-A', 5);
  advanceSessionWatermark(state, 'session-B', 2);
  assert.equal(sessionWatermark(state, 'session-A'), 5);
  assert.equal(sessionWatermark(state, 'session-B'), 2, 'B 独立于 A 推进（共享单字段下 B 会被 5 抑制）');

  // max 语义（旧单字段 Math.max 等价）。
  advanceSessionWatermark(state, 'session-A', 3);
  assert.equal(sessionWatermark(state, 'session-A'), 5, 'max semantic: never regress');

  // 交替推进（保活并存绑定的形态）。
  advanceSessionWatermark(state, 'session-B', 9);
  advanceSessionWatermark(state, 'session-A', 6);
  assert.equal(sessionWatermark(state, 'session-B'), 9);
  assert.equal(sessionWatermark(state, 'session-A'), 6);

  // 惰性建账：无表 state 也工作（index.ts 组合根 / 既有夹具未列字段）。
  assert.ok(state.sessionWatermarks instanceof Map);
});

test('验收 5（清账）：clearSessionWatermark 幂等清源会话账目，账目不跨绑定残留', () => {
  const state = { lastSeq: -1 } as RuntimeState;
  adoptLegacyWindow(state);
  advanceSessionWatermark(state, 'session-source', 7);
  advanceSessionWatermark(state, 'session-target', 1);
  clearSessionWatermark(state, 'session-source');
  assert.equal(sessionWatermark(state, 'session-source'), -1, 'source account cleared');
  assert.equal(sessionWatermark(state, 'session-target'), 1, 'other accounts untouched');
  clearSessionWatermark(state, 'session-source');
  assert.equal(sessionWatermark(state, 'session-source'), -1, 'idempotent');
  // 无表 state 上清账不抛（惰性语义）。
  clearSessionWatermark({ lastSeq: -1 } as RuntimeState, 'session-x');
});


test('batcher：批窗口内事件按上游盖章原样透传（sink 语义不变）', async () => {
  const delivered: PresentationEvent[][] = [];
  const batcher = new EventBatcher((batch) => delivered.push(batch), 5, loggerStub());
  batcher.push({ seq: 1, kind: 'user_message', payload: {}, sessionId: 'session-1' });
  batcher.push({ seq: 2, kind: 'turn', payload: {}, sessionId: 'session-1' });
  await new Promise((resolve) => setTimeout(resolve, 25));
  assert.deepEqual(
    delivered[0]!.map((event) => event.sessionId),
    ['session-1', 'session-1'],
    'addresses ride the window untouched — one batch, one session',
  );
  batcher.close();
});


interface FakeAgent {
  model: AgentHandle['agent']['model'];
  id: string;
  ctx: { get: (name: string) => unknown; on: (name: string, listener: never) => () => boolean };
  session: {
    id: string;
    header: { cwd: string; id: string };
    seq: number;
    snapshotEvents: () => Array<{ seq: number; type: string; data: unknown }>;
    append: () => void;
  };
  status: string;
  cancel: () => void;
  whenIdle: () => Promise<void>;
  dispose: () => Promise<void>;
  followup: () => void;
  inject: () => void;
  steer: () => void;
}

function makeFakeAgent(
  sessionId: string,
  options?: { seq?: number; events?: Array<{ seq: number; type: string; data: unknown }> },
): FakeAgent {
  return {
    model: testAgentModel(),
    // 宿主合同：Agent.id 是 SessionId（"Session-backed Agent identity"）——
    // 真机上与 session.id 同值；夹具按同值构造，保持全流单一地址。
    id: sessionId,
    ctx: {
      get: () => undefined,
      on: () => () => false,
    },
    status: 'idle',
    session: {
      id: sessionId,
      header: { cwd: '/tmp/workspace', id: sessionId },
      seq: options?.seq ?? 3,
      snapshotEvents: (): Array<{ seq: number; type: string; data: unknown }> => options?.events ?? [],
      append: () => {},
    },
    cancel: () => {},
    whenIdle: async () => {},
    dispose: async () => {},
    followup: () => {},
    inject: () => {},
    steer: () => {},
  };
}

interface E2eHarness {
  state: RuntimeState;
  ctx: Context;
  config: Parameters<typeof enterChat>[1];
  logger: Logger;
  pushed: PresentationEvent[];
  listeners: Map<string, Array<(...args: unknown[]) => void>>;
}

function makeE2eHarness(agent: FakeAgent): E2eHarness {
  const pushed: PresentationEvent[] = [];
  const listeners = new Map<string, Array<(...args: unknown[]) => void>>();
  const native: NativeBinding = {
    startTui: () => {},
    pushEvents: (batch) => {
      pushed.push(...batch);
    },
    dispose: () => {},
  };
  const ctx = {
    get: (_name: string): unknown => undefined,
    on: (name: string, listener: (...args: unknown[]) => void): (() => boolean) => {
      const bucket = listeners.get(name) ?? [];
      bucket.push(listener);
      listeners.set(name, bucket);
      return () => false;
    },
    settings: {
      register: (_ns: unknown, _schema: unknown, _opts: unknown): unknown => ({
        get: () => ({}),
        watch: () => () => {},
        update: async () => {},
      }),
    },
  } as unknown as Context;
  const state = {
    disposed: false,
    inputStopped: false,
    resyncRequested: false,
    sessions: { flush: async () => {}, get: () => undefined, list: () => [] },
    session: agent.session,
    handle: { agent } as unknown as AgentHandle,
    native,
    batcher: null,
    disposeListener: null,
    disposeVisibilityWatch: null,
    toolPresenter: null,
    approvalAnswerer: null,
    disposeApproval: null,
    questionBridge: null,
    disposeQuestions: null,
    commandBridge: null,
    disposeCommands: null,
    disposeQueueWatch: null,
    configStore: null,
    displayEffective: null,
    statusEffective: null,
    thinkingCollapsed: true,
    recomputeConfigs: null,
    restartBusy: false,
    inputLockRequestId: null,
    tuiReady: true,
    modelSelectionRef: { current: { provider: 'p', model: 'm' }, assembled: undefined },
    modelCatalogRevision: 0,
    permissionCatalogRevision: 0,
    disposePermissionCatalogWatch: null,
    disposeAdaptersWatch: null,
    lastSeq: 2,
    snapshotBuilder: null,
    disposeSnapshotTimer: null,
    workSurfaces: null,
    submitLane: new SubmitLane(),
    queueProjection: new SubmissionQueueProjection(),
    fileReferenceQuery: null,
    transitionCoordinator: new AgentTransitionCoordinator(),
  } as unknown as RuntimeState;
  adoptLegacyWindow(state);
  const config = { batchDelayMs: 1 } as unknown as Parameters<typeof enterChat>[1];
  return { state, ctx, config, logger: loggerStub(), pushed, listeners };
}

test('验收 1+3（端到端）：enterChat 全发射面盖本会话址 + 水位按会话入账', async () => {
  // Host contract: `session.seq` is the next seq; the replay snapshot is the
  // complete log (max seq = seq - 1).
  const agent = makeFakeAgent('session-e2e', {
    events: [0, 1, 2].map((seq) => ({
      seq, type: 'user/message', data: { content: [{ type: 'text', text: `seed-${seq}` }] },
    })),
  });
  const h = makeE2eHarness(agent);
  h.state.callbacks = composeRuntimeCallbacks(h.ctx, h.config, h.state, h.logger);

  await enterChat(h.ctx, h.config, h.state, h.logger, h.state.handle!, true);

  // 水位入账：重放卷实际最大 seq = 2。
  assert.equal(sessionWatermark(h.state, 'session-e2e'), 2, 'enterChat books the session watermark');

  // replay 批（tuiAlreadyStarted 分支）：session_reset + initialEvents +
  // chat_start —— 全部盖本会话址。
  const reset = h.pushed.find((e) => e.kind === 'session_reset');
  const chatStart = h.pushed.find((e) => e.kind === 'chat_start');
  assert.ok(reset && chatStart, 'replay batch carried both control bookends');
  assert.equal(reset!.sessionId, 'session-e2e');
  assert.equal(chatStart!.sessionId, 'session-e2e');
  assert.equal(reset!.sessionId, (reset!.payload as { sessionId: string }).sessionId,
    'acceptance 7 on the live path: envelope === payload');
  assert.equal(chatStart!.sessionId, (chatStart!.payload as { sessionId: string }).sessionId);

  // live 监听面：向真实 listener 投递 seq 3（expected = 3，无 gap）。
  const sessionListener = h.listeners.get('session/event')?.[0];
  assert.ok(sessionListener, 'session/event listener registered');
  sessionListener!(
    agent.session,
    sessionEvent({ seq: 3, type: 'user/message', data: { content: [{ type: 'text', text: 'hi' }] } }),
  );
  sessionListener!(agent.session, sessionEvent({ seq: 4, type: 'turn/start', data: {} }));
  await new Promise((resolve) => setTimeout(resolve, 30));
  const live = h.pushed.filter((e) => e.seq === 3 || e.seq === 4);
  assert.ok(live.length >= 2, 'live projections delivered through the batcher');
  for (const event of live) assert.equal(event.sessionId, 'session-e2e', 'listener-surface envelope stamped');
  assert.equal(sessionWatermark(h.state, 'session-e2e'), 4, 'watermark advanced per session');

  // assistant-stream 面：transient delta 盖址 + 不推水位。
  const streamListener = h.listeners.get('agent/assistant-stream')?.[0];
  assert.ok(streamListener, 'assistant-stream listener registered');
  streamListener!({ agent, frame: { type: 'start', turn: 1, step: 1 } } as never);
  streamListener!({ agent, frame: { type: 'chunk', chunk: { type: 'text-delta', index: 0, text: 'hello' } } } as never);
  await new Promise((resolve) => setTimeout(resolve, 30));
  const transient = h.pushed.find((e) => e.kind === 'assistant_chunk');
  assert.ok(transient, 'transient frame delivered');
  assert.equal(transient!.sessionId, 'session-e2e', 'stream-watch surface stamped');
  assert.equal(sessionWatermark(h.state, 'session-e2e'), 4, 'transient delta never advances the watermark');

  // control 出口（status_snapshot lane 之外，快照 builder 为 null 时经
  // pushControlNew 的其它 control）—— 至少 command_result 面已单测盖章。
});

test('lifecycle direct-start：重放 seal 失败时不发布窗口、不推进水位', async () => {
  // 2,600 events cross the 2,048 history-batch threshold. This native has no
  // history transport, so `deliverReplayBatch` refuses the large replay after
  // `startTui` instead of ring-jamming it. a failed delivery must not
  // publish `deliveredWindow` nor advance the session watermark.
  const events = Array.from({ length: 2_600 }, (_, index) => ({
    seq: index,
    type: 'user/message',
    data: { content: [{ type: 'text', text: `seed-${index}` }] },
  }));
  const agent = makeFakeAgent('session-direct-fail', { seq: 2_600, events });
  const h = makeE2eHarness(agent);
  h.state.callbacks = composeRuntimeCallbacks(h.ctx, h.config, h.state, h.logger);
  h.state.tuiReady = false;

  assert.equal(
    await enterChat(h.ctx, h.config, h.state, h.logger, h.state.handle!, false),
    false,
    'direct start reports the failed replay',
  );
  assert.equal(h.state.deliveredWindow ?? null, null, 'no window is published without delivered history');
  assert.equal(sessionWatermark(h.state, 'session-direct-fail'), -1, 'the watermark does not advance either');
});

test('验收 1（resync 面）：seq gap 触发的 resync control 盖本会话址', async () => {
  const agent = makeFakeAgent('session-gap', {
    // Host contract: `seq` is the next seq, so the replay snapshot's maximum
    // must be `seq - 1`. The rebind books the replay watermark from that real
    // maximum; an event two ahead of it is a genuine gap.
    seq: 5,
    events: [
      { seq: 3, type: 'user/message', data: { content: [{ type: 'text', text: 'a' }] } },
      { seq: 4, type: 'assistant/message', data: { message: { content: [{ type: 'text', text: 'b' }] } } },
    ],
  });
  const h = makeE2eHarness(agent);
  h.state.callbacks = composeRuntimeCallbacks(h.ctx, h.config, h.state, h.logger);
  await enterChat(h.ctx, h.config, h.state, h.logger, h.state.handle!, true);

  // The live gap branch must rebuild work-surface origin inputs from the same
  // authoritative resync log (entry-owned observation surface).
  const entry = windowOf(h.state)!;
  const reseeds: Array<{ sessionId: string; seqs: number[] }> = [];
  const bridge = entry.workSurfaces!;
  bridge.reseed = ((sessionId: string, events: readonly unknown[]) => {
    reseeds.push({
      sessionId,
      seqs: (events as readonly { seq: number }[]).map((event) => event.seq),
    });
    return true;
  }) as typeof bridge.reseed;
  const sessionListener = h.listeners.get('session/event')?.[0]!;
  // expected = 5（seq 6 - 1）；直接投 6 → SEQ GAP → resync 面触发。
  sessionListener!(
    agent.session,
    sessionEvent({ seq: 6, type: 'user/message', data: { content: [{ type: 'text', text: 'after gap' }] } }),
  );
  await new Promise((resolve) => setTimeout(resolve, 30));
  const resync = h.pushed.find((e) => e.kind === 'resync');
  assert.ok(resync, 'gap produced the resync control');
  assert.equal(resync!.sessionId, 'session-gap', 'resync surface stamped');
  assert.equal(sessionWatermark(h.state, 'session-gap'), 6, 'watermark advanced to the gapped event');
  assert.deepEqual(reseeds, [{ sessionId: 'session-gap', seqs: [3, 4] }], 'seq-gap resync reseeds work-surface origin from the authoritative log');
});

test('验收 5（切换全序）：源账目随保活存活、目标会话入账 —— 记账无泄漏', async () => {
  const seed = (sessionId: string) => makeFakeAgent(sessionId, {
    events: [0, 1, 2].map((seq) => ({
      seq, type: 'user/message', data: { content: [{ type: 'text', text: `${sessionId}-${seq}` }] },
    })),
  });
  const sourceAgent = seed('session-source');
  const h = makeE2eHarness(sourceAgent);
  let userSection = { language: 'en', status: { items: { workdir: false } } };
  const settings = { describe: () => [{ ns: 'dsh-build', revision: 1, user: userSection, base: {} }] };
  const initialCtx = { ...h.ctx, settings } as unknown as Context;
  h.state.callbacks = composeRuntimeCallbacks(initialCtx, h.config, h.state, h.logger);
  await enterChat(initialCtx, h.config, h.state, h.logger, h.state.handle!, true);
  assert.equal(sessionWatermark(h.state, 'session-source'), 2, 'source account booked');

  h.state.configStore!.applyScalarSettings({ language: 'zh' }, 'session');
  h.state.recomputeConfigs!();
  userSection = { language: 'en', status: { items: { workdir: true } } };
  assert.equal(h.state.statusEffective?.workdir, false);

  const targetAgent = seed('session-target');
  const calls = { flush: 0 };
  const ctxWithAgents = {
    ...initialCtx,
    get: (name: string): unknown => {
      if (name === 'agents') {
        return {
          resume: async () => ({ agent: targetAgent, dispose: async () => {} }),
        };
      }
      if (name === 'sessionPersistence') {
        return { list: async () => [{ id: 'session-target' }, { id: 'session-source' }] };
      }
      return undefined;
    },
  } as unknown as Context;
  h.state.sessions = {
    flush: async () => {
      calls.flush += 1;
    },
    get: () => undefined,
    list: () => [],
  } as unknown as RuntimeState['sessions'];
  h.state.callbacks = composeRuntimeCallbacks(ctxWithAgents, h.config, h.state, h.logger);
  const receipt = await switchIntoSession(ctxWithAgents, h.config, h.state, h.logger, 'session-target');
  assert.equal(receipt?.status, 'committed', 'switch committed');
  const switchResult = h.pushed.slice().reverse().find((event) => event.kind === 'command_result');
  assert.equal(switchResult?.sessionId, 'session-target');
  assert.equal((switchResult?.payload as { toast?: boolean }).toast, true);
  assert.equal(calls.flush, 1);

  // （机制改写）：切换不再 dispose 源 —— 源会话句柄与绑定活进
  // 活会话表，其水位账**随之存活**（清账点移至 teardown/fork 的句柄死亡
  // 路径）；目标会话由自己的 enterChat 入账。账目隔离与无泄漏语义不变。
  assert.equal(sessionWatermark(h.state, 'session-source'), 2,
    'source account SURVIVES the switch (keep-alive; cleared only at handle death)');
  assert.equal(sessionWatermark(h.state, 'session-target'), 2,
    'target account booked by its own enterChat');
  assert.equal(String(h.state.session?.id), 'session-target');
  assert.equal(h.state.statusEffective?.workdir, true);
  assert.equal(h.state.languageEffective, 'en');

  const back = await switchIntoSession(ctxWithAgents, h.config, h.state, h.logger, 'session-source');
  assert.equal(back?.status, 'committed');
  assert.equal(String(h.state.session?.id), 'session-source');
  assert.equal(h.state.statusEffective?.workdir, true);
  assert.equal(h.state.languageEffective, 'zh');
});

test('验收 5（guard 记账键）：同 generation + 异身份拒绝投递（消费语义等价背书）', () => {
  const agent = makeFakeAgent('session-1');
  const state = {
    disposed: false,
    inputStopped: false,
    handle: { agent } as unknown as AgentHandle,
    session: agent.session,
    transitionCoordinator: new AgentTransitionCoordinator(),
  } as unknown as RuntimeState;
  adoptLegacyWindow(state);
  // 直接 import 会引入循环（session-transition ← state 类型面）；这里经
  // handleAction 的 approve 臂不可行 —— 改为直接构造等价断言：token 捕获于
  // A 会话，accepts 用 B 会话身份必拒。经真实 coordinator 类。
  const coordinator = state.transitionCoordinator;
  const token = coordinator.capture({ sessionId: 'session-1', agentRef: agent });
  assert.equal(
    coordinator.accepts(token, { sessionId: 'session-2', agentRef: agent }),
    false,
    'same generation + different session identity → refused',
  );
  assert.equal(
    coordinator.accepts(token, { sessionId: 'session-1', agentRef: agent }),
    true,
    'same generation + same identity → allowed',
  );
});



// F-C: the real recomputeSettings path hands off the effective-window

test('only adoption or a confirmed edit moves the background output bridge to a new interval', async () => {
  const dir = mkdtempSync(join(tmpdir(), 'dsh-build-throttle-'));
  const agent = makeFakeAgent('session-throttle');
  agent.session.header.cwd = dir;
  const h = makeE2eHarness(agent);
  const ctx = { ...h.ctx, settings: { describe: () => [{ ns: 'dsh-build', revision: 1 }] } } as typeof h.ctx;
  h.state.callbacks = composeRuntimeCallbacks(ctx, h.config, h.state, h.logger);
  try {
    await enterChat(ctx, h.config, h.state, h.logger, h.state.handle!, true);
    // Replace the (jobs-less) real bridge with a spy; recompute reads the
    // state field at call time, exactly as the production path does.
    (h.state.workSurfaces as unknown as { dispose?: () => void } | null)?.dispose?.();
    const refreshes: boolean[] = [];
    bindTestWindow(h.state, {
      workSurfaces: {
        refresh: (initial = false) => {
          refreshes.push(initial);
          return Promise.resolve();
        },
        dispose: () => {},
      } as unknown as RuntimeState['workSurfaces'],
    });
    const config = h.config as unknown as { jobOutputThrottle?: { get: () => unknown } };
    let userThrottle: unknown;
    config.jobOutputThrottle = { get: () => userThrottle };

    // No value change → no boundary refresh.
    h.state.recomputeConfigs!();
    assert.deepEqual(refreshes, [], 'unchanged effective value does not refresh');

    userThrottle = '3s';
    h.state.recomputeConfigs!();
    assert.deepEqual(refreshes, [], 'a projection does not adopt new saved values');
    const store = h.state.configStore!;
    assert.equal(store.adoptLatest(), true);
    h.state.recomputeConfigs!();
    assert.deepEqual(refreshes, [false], 'user-scope change hands the boundary to the bridge');

    await updateWorkspaceSection(store.projectSettingsPath(), () => ({ jobOutputThrottle: '10s' }));
    store.applyScalarSettings({ jobOutputThrottle: '10s' }, 'project');
    h.state.recomputeConfigs!();
    assert.deepEqual(refreshes, [false, false], 'project-scope change hands the boundary');

    // Session layer (in-memory /settings layer).
    h.state.configStore!.applyScalarSettings({ jobOutputThrottle: 'off' }, 'session');
    h.state.recomputeConfigs!();
    assert.deepEqual(refreshes, [false, false, false], 'session-scope change hands the boundary');
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});


test('an oversized direct start on a basic binding is refused before the TUI starts', async () => {
  // The 's probe: 2,600 synthetic events over the live-ring threshold on
  // a binding with only the basic start/push/dispose surface. The transport
  // requirement is checked BEFORE the console or the TUI is taken.
  const agent = makeFakeAgent('session-big', {
    seq: 2601,
    events: Array.from({ length: 2600 }, (_, seq) => ({
      seq, type: 'user/message', data: { content: [{ type: 'text', text: `seed-${seq}` }] },
    })),
  });
  const h = makeE2eHarness(agent);
  h.state.callbacks = composeRuntimeCallbacks(h.ctx, h.config, h.state, h.logger);
  let starts = 0;
  let disposes = 0;
  h.state.native = {
    startTui: () => { starts += 1; },
    pushEvents: () => {},
    dispose: () => { disposes += 1; },
  } as unknown as NativeBinding;
  h.state.tuiReady = false;

  const entered = await enterChat(h.ctx, h.config, h.state, h.logger, h.state.handle!, false);
  assert.equal(entered, false, 'the oversized replay is refused on a binding without the history transport');
  assert.equal(starts, 0, 'startTui never runs for a replay that cannot be delivered');
  assert.equal(disposes, 0, 'no native thread was started, so nothing needs disposal');
  assert.equal(h.state.tuiReady, false, 'the ready gate never opens');
  assert.equal(h.state.deliveredWindow, undefined, 'no window is published for a refused replay');
  assert.equal((h.state as { consoleCapture?: unknown }).consoleCapture, undefined,
    'the console was never captured for a refused start');
});

test('a failed delivery after startTui disposes the binding and closes the ready gate', async () => {
  // startTui succeeds, then the replay delivery fails: the half-started TUI
  // must be unwound completely — native thread, ready gate and console.
  const agent = makeFakeAgent('session-fail', {
    events: [0, 1, 2].map((seq) => ({
      seq, type: 'user/message', data: { content: [{ type: 'text', text: `seed-${seq}` }] },
    })),
  });
  const h = makeE2eHarness(agent);
  h.state.callbacks = composeRuntimeCallbacks(h.ctx, h.config, h.state, h.logger);
  let starts = 0;
  let disposes = 0;
  h.state.native = {
    startTui: () => { starts += 1; },
    pushEvents: () => { throw new Error('ingress refused the replay'); },
    dispose: () => { disposes += 1; },
  } as unknown as NativeBinding;
  h.state.tuiReady = false;

  const entered = await enterChat(h.ctx, h.config, h.state, h.logger, h.state.handle!, false);
  assert.equal(entered, false, 'a failed replay delivery fails the entry');
  assert.equal(starts, 1, 'the TUI had started before the failure');
  assert.equal(disposes, 1, 'the started native binding is disposed exactly once');
  assert.equal(h.state.tuiReady, false, 'the ready gate is closed again');
  assert.equal(h.state.deliveredWindow, undefined, 'no window is published for a refused replay');
  assert.ok((h.state as { consoleCapture?: unknown }).consoleCapture == null,
    'the console was released back to the process');
});
