/**
 * （保活切换状态机）—— switch-observe 相位序与活会话表。
 *
 * 合同（合同 6/6a/6b）：
 * 切走 = 换观察目标：源回合不被 cancel、源句柄不被 dispose；
 * - 源会话绑定（listener/stream watch/桥/快照定时器/batcher）活进活会话表，
 *   切回活会话走「重绑观察」—— 不调 `agents.resume`（合同 6a），同一句柄
 *   可重复 rebind、旧订阅零泄漏（合同 6b，本文件用例必须最先红后绿）；
 * - live 但不在表内的外部会话仍 `resume.target_live` 拒绝（fail-closed）；
 * 切走路径零 `clear`/零 resolve（中间态防线； 全量钉在）；
 * - teardown 语义不回归：fatal 统一 teardown；进程退出 cancel 全部活会话
 *   句柄并逐会话 flush。
 *
 * 使用可控制的宿主事件和真实切换协调器验证重绑期间的归属。
 */
import { loadAddon } from './helpers/native.js';
import { bindSessionRelease } from '../src/runtime/session-release.js';
import { projectionRead } from './helpers/projections.js';
import { test } from 'node:test';
import assert from 'node:assert/strict';
import type { Context, Logger } from '@deepseek-ai/cordis';
import type { AgentHandle } from '@deepseek-ai/dsh-agent';

import { composeRuntimeCallbacks, handleAction, switchIntoSession } from '../src/index.js';
import { enterChat } from '../src/lifecycle.js';
import { ensureLiveEntry, unbindChatWindow } from '../src/runtime/live-entry.js';
import { teardown } from '../src/runtime/teardown.js';
import { applyModelSelection } from '../src/actions.js';
import type { RuntimeState } from '../src/index.js';
import { liveTableOf, type LiveSessionEntry } from '../src/runtime/state.js';
import { sessionWatermark } from '../src/runtime/state.js';
import { setUiLocale } from '../src/i18n.js';
import { pushModelDetail } from '../src/pickers.js';
import { CLAIM_RECEIPT_MS } from '../src/runtime/submission-queue.js';
import { pushQueueSnapshot, sendNowQueueItem } from '../src/runtime/queue-actions.js';
import { AgentTransitionCoordinator } from '../src/runtime/agent-transition.js';
import type { NativeBinding, PresentationEvent, PluginConfig } from '../src/types.js';
import { RuntimeSnapshotBuilder } from '../src/runtime/snapshot.js';
import type { SessionLike, StatusSnapshotPayload } from '../src/runtime/snapshot.js';
import { testAgentModel, withTestAgentModel, adoptLegacyWindow, bindTestWindow, windowOf, activeModelSelectionOf } from './helpers/window.js';

setUiLocale('zh');

const flush = (): Promise<void> => new Promise((resolve) => setTimeout(resolve, 25));

interface FakeSession {
  id: string;
  header: { cwd: string; id: string };
  seq: number;
  events: Array<{ seq: number; type: string; data?: unknown }>;
  snapshotEvents(): Array<{ seq: number; type: string; data?: unknown }>;
  append(event: { type: string }): void;
}

interface FakeAgent {
  model: AgentHandle['agent']['model'];
  id: string;
  status: string;
  session: FakeSession;
  ctx: { get(name: string): unknown; on(name: string, listener: unknown): () => boolean };
  followup(message: unknown): void;
  inject(): void;
  steer(message: unknown): void;
  cancel(cause?: unknown, opts?: unknown): void;
  whenIdle(): Promise<void>;
}

interface Harness {
  ctx: Context;
  config: PluginConfig;
  state: RuntimeState;
  logger: Logger;
  pushed: PresentationEvent[];
  errors: string[];
  resumeCalls: string[];
  disposedHandles: string[];
  cancelCounts: Map<string, number>;
  flushCounts: Map<string, number>;
  busCounts(): Map<string, number>;
  listeners(name: string): Array<(...args: unknown[]) => void>;
  agents: Map<string, FakeAgent>;
  makeAgent(agentId: string, sessionId: string): FakeAgent;
  handleOf(agent: FakeAgent): AgentHandle;
  fire(name: string, ...args: unknown[]): void;
}

function makeHarness(): Harness {
  const bus = new Map<string, Set<(...args: unknown[]) => void>>();
  const pushed: PresentationEvent[] = [];
  const errors: string[] = [];
  const resumeCalls: string[] = [];
  const disposedHandles: string[] = [];
  const cancelCounts = new Map<string, number>();
  const flushCounts = new Map<string, number>();
  const agents = new Map<string, FakeAgent>();

  const makeAgent = (agentId: string, sessionId: string): FakeAgent => {
    const session: FakeSession = {
      id: sessionId,
      header: { cwd: '/tmp/workspace', id: sessionId },
      seq: 1,
      events: [{ seq: 0, type: 'user/message' }],
      snapshotEvents: () => session.events,
      append: (event) => {
        session.events.push({ seq: session.seq, type: event.type });
        session.seq += 1;
      },
    };
    const agent: FakeAgent = {
      model: testAgentModel(),
      id: agentId,
      status: 'idle',
      session,
      ctx: { get: () => undefined, on: () => () => false },
      followup: () => {},
      inject: () => {},
      steer: () => {},
      cancel: () => {
        cancelCounts.set(agentId, (cancelCounts.get(agentId) ?? 0) + 1);
      },
      whenIdle: async () => {},
    };
    agents.set(sessionId, agent);
    return agent;
  };

  const handleOf = (agent: FakeAgent): AgentHandle =>
    ({
      agent,
      dispose: async () => {
        disposedHandles.push(String(agent.session.id));
      },
    }) as unknown as AgentHandle;

  makeAgent('agent-a', 'session-a');
  makeAgent('agent-b', 'session-b');

  const ctx = {
    get: (name: string): unknown => {
      if (name === 'agents') {
        return {
          resume: async (opts: { resumeSessionId: string }) => {
            const id = String(opts.resumeSessionId);
            resumeCalls.push(id);
            return handleOf(agents.get(id) ?? makeAgent(`agent-${id}`, id));
          },
          create: async () => {
            const n = resumeCalls.length + 100;
            return handleOf(makeAgent(`agent-created-${n}`, `session-created-${n}`));
          },
        };
      }
      if (name === 'sessionPersistence') {
        return {
          list: async () => [
            { header: { id: 'session-a', createdAt: 1, cwd: '/tmp/workspace' } },
            { header: { id: 'session-b', createdAt: 1, cwd: '/tmp/workspace' } },
          ],
        };
      }
      return undefined;
    },
    on: (name: string, listener: (...args: unknown[]) => void): (() => boolean) => {
      const set = bus.get(name) ?? new Set<(...args: unknown[]) => void>();
      set.add(listener);
      bus.set(name, set);
      return () => {
        set.delete(listener);
        return set.size === 0;
      };
    },
    settings: {
      register: () => ({ get: () => ({}), watch: () => () => {}, update: async () => {} }),
    },
  } as unknown as Context;

  const native: NativeBinding = {
    startTui: () => {},
    pushEvents: (batch) => pushed.push(...batch),
    dispose: () => {},
  };

  const sessions = {
    flush: async (session: FakeSession) => {
      flushCounts.set(session.id, (flushCounts.get(session.id) ?? 0) + 1);
    },
    get: () => undefined,
    list: () => [],
  };

  const state = {
    disposed: false,
    inputStopped: false,
    resyncRequested: false,
    sessions,
    session: null,
    handle: null,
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
    languageEffective: null,
    startupModeEffective: null,
    sessionStartupEffective: null,
    jobOutputThrottleEffective: null,
    settingsScope: 'session',
    settingsRevision: 0,
    resumePickerRevision: 0,
    resumePickerFrameRevision: 0,
    resumePickerWatch: null,
    resumeSearch: null,
    lastScreenMode: null,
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
    lastSeq: -1,
    snapshotBuilder: null,
    disposeSnapshotTimer: null,
    workSurfaces: null,
    fileReferenceQuery: null,
    transitionCoordinator: new AgentTransitionCoordinator(),
    deliveredWindow: null,
    durableTurnLoadWatermark: 0,
  } as unknown as RuntimeState;
  adoptLegacyWindow(state);

  return {
    ctx,
    config: { batchDelayMs: 1 } as unknown as PluginConfig,
    state,
    logger: {
      info: () => {},
      warn: () => {},
      error: (msg: string) => errors.push(String(msg)),
      debug: () => {},
    } as unknown as Logger,
    pushed,
    errors,
    resumeCalls,
    disposedHandles,
    cancelCounts,
    flushCounts,
    listeners: (name) => [...(bus.get(name) ?? [])],
    busCounts: () => {
      const out = new Map<string, number>();
      for (const [name, set] of bus) out.set(name, set.size);
      return out;
    },
    agents,
    makeAgent,
    handleOf,
    fire: (name: string, ...args: unknown[]): void => {
      for (const listener of [...(bus.get(name) ?? [])]) listener(...args);
    },
  };
}


/** Official tokenUsage totals for the fake log fixtures (all samples add). */
function officialUsageOf(events: FakeSession['events']): {
  uncachedInputTokens: number;
  outputTokens: number;
  cacheReadTokens: number;
  cacheWriteTokens: number;
} {
  let uncachedInputTokens = 0;
  let outputTokens = 0;
  let cacheReadTokens = 0;
  let cacheWriteTokens = 0;
  for (const event of events) {
    if (event.type !== 'assistant/message') continue;
    const data = event.data as { usage?: Record<string, unknown> } | undefined;
    const usage = data?.usage;
    if (usage === undefined) continue;
    uncachedInputTokens += typeof usage.inputTokens === 'number' ? usage.inputTokens : 0;
    outputTokens += typeof usage.outputTokens === 'number' ? usage.outputTokens : 0;
    cacheReadTokens += typeof usage.cacheReadTokens === 'number' ? usage.cacheReadTokens : 0;
    cacheWriteTokens += typeof usage.cacheWriteTokens === 'number' ? usage.cacheWriteTokens : 0;
  }
  return { uncachedInputTokens, outputTokens, cacheReadTokens, cacheWriteTokens };
}

function lastStatusValues(pushes: readonly PresentationEvent[]): StatusSnapshotPayload['values'] {
  const last = [...pushes].reverse().find((event) => event.kind === 'status_snapshot');
  assert.ok(last !== undefined, 'expected a status_snapshot');
  return (last.payload as unknown as StatusSnapshotPayload).values;
}

/** Append one provider-reported cache sample to a fake session log. */
function addReportedCacheSample(agent: FakeAgent, turn = 1): void {
  agent.session.events.push({
    seq: agent.session.seq,
    type: 'assistant/message',
    data: {
      turn,
      step: 1,
      stream: [],
      usage: { inputTokens: 10, outputTokens: 5, cacheReadTokens: 4, cacheWriteTokens: 2 },
    },
  });
  agent.session.seq += 1;
}

/** Append a sample that omits both cache fields and publish it on the fake bus. */
function fireOmittedCacheSample(h: Harness, agent: FakeAgent, turn = 2): void {
  agent.session.events.push({
    seq: agent.session.seq,
    type: 'assistant/message',
    data: { turn, step: 1, stream: [], usage: { inputTokens: 20, outputTokens: 5 } },
  });
  agent.session.seq += 1;
  h.fire('session/event', agent.session, agent.session.events.at(-1));
}

/**
 * Install a real snapshot builder for `agent`'s live entry, with the fake
 * official tokenUsage projection derived from the same log. The builder's
 * session dependency intentionally follows the **current window** (like
 * production); callers must pass the event's own session when folding.
 */
function installUsageBuilder(
  h: Harness,
  agent: FakeAgent,
  handle: AgentHandle,
): { builder: RuntimeSnapshotBuilder; pushes: PresentationEvent[]; entry: LiveSessionEntry } {
  const entry = ensureLiveEntry(h.state, handle);
  const pushes: PresentationEvent[] = [];
  const builder = new RuntimeSnapshotBuilder(
    {
      session: () => h.state.session as unknown as SessionLike,
      currentSelection: () => ({ provider: 'p', model: 'm' }),
      permission: () => null,
      sessionName: () => null,
      projections: {
        getProjections: () => projectionRead({ tokenUsage: officialUsageOf(agent.session.events) }, agent.session.seq - 1),
      },
      jobs: null,
      git: { get: async () => null },
      canPush: () => true,
      locale: () => 'zh',
    },
    (event) => pushes.push(event),
  );
  entry.snapshotBuilder = builder;
  bindTestWindow(h.state, { snapshotBuilder: builder });
  return { builder, pushes, entry };
}

/** Bind session-a as the starting window (same shape as the picker first entry). */
async function bindInitial(h: Harness): Promise<void> {
  h.state.callbacks = composeRuntimeCallbacks(h.ctx, h.config, h.state, h.logger);
  const ok = await enterChat(h.ctx, h.config, h.state, h.logger, h.handleOf(h.agents.get('session-a')!), true);
  assert.equal(ok, true, 'initial chat entry must succeed');
  await flush();
}

function queueFrames(h: Harness): string[][] {
  return h.pushed.filter(event => event.kind === 'submission_queue').map(event =>
    (event.payload as { items: { id: string }[] }).items.map(item => item.id));
}

function claim(h: Harness, id: string): void {
  h.fire('agent/inbox/claimed', { agent: h.state.handle!.agent, message: { id } });
}

for (const kind of ['user', 'disposed'] as const) {
  test(`queue watch: ${kind} teardown stops expiry and notifications before surface cleanup`, async t => {
    const h = makeHarness();
    await bindInitial(h);
    t.mock.timers.enable({ apis: ['Date', 'setTimeout'] });
    const agent = h.state.handle!.agent;
    Object.assign(agent, { inbox: { nextStep: [], nextTurn: [] } });
    claim(h, 'before-exit');
    assert.deepEqual(queueFrames(h).at(-1), ['before-exit']);
    const done = teardown(h.state, { kind }, h.logger);
    try {
      assert.equal(h.state.disposed, true);
      assert.equal(h.state.tuiReady, true);
      assert.equal(h.state.handle!.agent, agent, 'teardown has not detached the watcher yet');
      h.pushed.length = 0;
      t.mock.timers.tick(CLAIM_RECEIPT_MS);
      assert.deepEqual(queueFrames(h), [], 'no timer push to the stopped UI');
      claim(h, 'late');
      h.fire('agent/status', { agent });
      pushQueueSnapshot(h.state);
      assert.deepEqual(queueFrames(h), []);
      assert.deepEqual(windowOf(h.state)!.queueProjection.claimReceipts(), []);
    } finally {
      await done;
    }
    assert.equal(h.busCounts().get('agent/inbox/claimed'), 0);
  });
}

test('a live switch keeps staged work, edits and receipts on the exact source until it rebinds', async () => {
  const h = makeHarness();
  await bindInitial(h);
  const a = windowOf(h.state)!;
  const queued = [{ id: 'host-A', content: [{ type: 'text', text: 'first' }] }];
  Object.assign(a.handle.agent, {
    inbox: { nextTurn: queued, nextStep: [] },
    followup: (message: typeof queued[number]) => queued.push(message),
  });
  let release!: () => void;
  const gate = new Promise<void>(resolve => { release = resolve; });
  a.submitLane.enqueue(() => true, () => gate, e => assert.fail(String(e)));
  handleAction(h.ctx, h.config, h.state, h.logger, {
    type: 'submit', text: 'original', submissionId: 'second', attempt: 1,
  });
  const pending = a.submitLane.snapshot()[0]!;
  assert.equal(a.submitLane.editText(pending.id, 'revised'), true);
  await switchIntoSession(h.ctx, h.config, h.state, h.logger, 'session-b');
  const b = windowOf(h.state)!;
  assert.equal(b.sessionId, 'session-b');
  assert.deepEqual(queueFrames(h).at(-1), []);
  assert.equal(b.submitLane.cancel(pending.id), false);
  h.pushed.length = 0;
  release();
  await a.submitLane.whenIdle();
  assert.deepEqual(queued.map(item => item.content[0]?.text), ['first', 'revised']);
  assert.deepEqual(h.pushed.filter(e => e.kind === 'submission-receipt' || e.kind === 'submission_queue'), []);
  assert.equal(a.submissions.deferred.size, 1);
  queued.shift();
  await switchIntoSession(h.ctx, h.config, h.state, h.logger, 'session-a');
  assert.equal(windowOf(h.state), a);
  assert.deepEqual(queueFrames(h).at(-1), [pending.id]);
  const receipts = h.pushed.filter(e => e.kind === 'submission-receipt');
  assert.equal(receipts.length, 1);
  assert.partialDeepStrictEqual(receipts[0]!.payload, {
    submissionId: 'second', instance: a.instance, recipient: a.sessionId, messageId: pending.id, acceptance: 'accepted',
  });
  assert.equal(a.submissions.deferred.size, 0);
  assert.deepEqual(h.disposedHandles, []);
});

test('queue watch: a claim during source flush cannot appear in the next session', async t => {
  const h = makeHarness();
  await bindInitial(h);
  t.mock.timers.enable({ apis: ['Date', 'setTimeout'] });
  // The queue was empty at both admission checks. The host can still claim
  // while the source is flushing, before its observation surfaces detach.
  h.state.sessions!.flush = async () => {
    claim(h, 'from-a');
    return true;
  };
  await switchIntoSession(h.ctx, h.config, h.state, h.logger, 'session-b');
  assert.equal(h.state.activeSessionId, 'session-b');
  assert.deepEqual(queueFrames(h).slice(-2), [['from-a'], []]);
  t.mock.timers.tick(400);
  claim(h, 'from-b');
  h.pushed.length = 0;
  t.mock.timers.tick(CLAIM_RECEIPT_MS - 1);
  assert.deepEqual(queueFrames(h), [], 'no wake-up from A while B is visible');
  t.mock.timers.tick(1);
  assert.deepEqual(queueFrames(h), [[]]);
});

test('queue watch: unbind, same-handle rebind and same-id replacement retire old callbacks', async t => {
  const h = makeHarness();
  await bindInitial(h);
  t.mock.timers.enable({ apis: ['Date', 'setTimeout'] });
  const handle = h.state.handle!;
  const entry = liveTableOf(h.state).get('session-a')!;
  const delayed = ['agent/inbox/inserted', 'agent/inbox/claimed', 'agent/inbox/discarded', 'agent/status']
    .flatMap(name => h.listeners(name));
  assert.equal(delayed.length, 4);
  claim(h, 'same-id');
  assert.deepEqual(unbindChatWindow(h.state, entry), []);
  h.pushed.length = 0;
  t.mock.timers.tick(CLAIM_RECEIPT_MS);
  assert.deepEqual(queueFrames(h), []);
  await enterChat(h.ctx, h.config, h.state, h.logger, handle, true);
  claim(h, 'same-id');
  h.pushed.length = 0;
  for (const listener of delayed) listener({ agent: handle.agent, message: { id: 'late' } });
  assert.deepEqual(queueFrames(h), [], 'a captured callback cannot regain ownership');
  assert.deepEqual(windowOf(h.state)!.queueProjection.claimReceipts().map(row => row.id), ['same-id']);
  const replacement = h.handleOf(h.makeAgent('recovered', 'session-a'));
  await enterChat(h.ctx, h.config, h.state, h.logger, replacement, true);
  assert.deepEqual(queueFrames(h), [[]]);
  t.mock.timers.tick(100);
  claim(h, 'same-id');
  h.pushed.length = 0;
  t.mock.timers.tick(CLAIM_RECEIPT_MS - 100);
  assert.deepEqual(queueFrames(h), []);
  t.mock.timers.tick(100);
  assert.deepEqual(queueFrames(h), [[]]);
});

test('queue watch: direct rebind retires the old watch before replay and resets a reused id', async t => {
  const h = makeHarness();
  await bindInitial(h);
  t.mock.timers.enable({ apis: ['Date', 'setTimeout'] });
  const handle = h.state.handle!;
  claim(h, 'again');
  const binding = enterChat(h.ctx, h.config, h.state, h.logger, handle, true);
  assert.deepEqual(windowOf(h.state)!.queueProjection.claimReceipts(), []);
  await binding;
  claim(h, 'again');
  t.mock.timers.tick(200);
  claim(h, 'again');
  h.pushed.length = 0;
  t.mock.timers.tick(CLAIM_RECEIPT_MS - 1);
  assert.deepEqual(queueFrames(h), []);
  t.mock.timers.tick(1);
  assert.deepEqual(queueFrames(h), [[]]);
});

test('queue watch: claims expire independently and discard affects only its own identity', async t => {
  const h = makeHarness();
  await bindInitial(h);
  t.mock.timers.enable({ apis: ['Date', 'setTimeout'] });
  const agent = h.state.handle!.agent;
  claim(h, 'a');
  t.mock.timers.tick(300);
  claim(h, 'b');
  claim(h, 'c');
  h.fire('agent/inbox/discarded', { agent, message: { id: 'c' } });
  assert.deepEqual(queueFrames(h).at(-1), ['a', 'b']);
  h.fire('agent/inbox/claimed', { agent, message: { id: 'shell', source: { kind: 'dsh-build' } } });
  h.pushed.length = 0;
  t.mock.timers.tick(CLAIM_RECEIPT_MS - 301);
  assert.deepEqual(queueFrames(h), []);
  t.mock.timers.tick(1);
  assert.deepEqual(queueFrames(h), [['b']]);
  t.mock.timers.tick(300);
  assert.deepEqual(queueFrames(h), [['b'], []]);
});

test('queue watch: a dispatch claim witnessed only by the agent scope still expires', async t => {
  const h = makeHarness();
  await bindInitial(h);
  t.mock.timers.enable({ apis: ['Date', 'setTimeout'] });
  const agent = h.state.handle!.agent;
  const row = { id: 'claimed-on-throw' };
  const nextTurn = [row];
  const local = makeHarness();
  Object.assign(agent, {
    ctx: local.ctx,
    status: 'running',
    inbox: { nextStep: [], nextTurn, remove: () => nextTurn.pop() !== undefined },
    steer() {
      local.fire('agent/inbox/claimed', { agent, message: row });
      throw new Error('after claim');
    },
  });
  assert.deepEqual(sendNowQueueItem(h.state, row.id), { status: 'sent', mode: 'steer' });
  assert.deepEqual(nextTurn, []);
  assert.deepEqual(queueFrames(h).at(-1), [row.id]);
  h.pushed.length = 0;
  t.mock.timers.tick(CLAIM_RECEIPT_MS);
  assert.deepEqual(queueFrames(h), [[]]);
});



test('切换窗口内落盘的 usage 样本：冻结窗口仍折 provenance，不把缺报当已上报', async () => {
  const h = makeHarness();
  await bindInitial(h);
  const agentB = h.agents.get('session-b')!;
  addReportedCacheSample(agentB);
  const { builder, pushes } = installUsageBuilder(h, agentB, h.handleOf(agentB));

  // enterChat seed 之后、restore 之前的真实窗口：事件已落盘并通过已注册的
  // session/event 订阅投递，但全局 inputStopped 会挡住 refresh/投屏。
  const originalSeed = builder.seedUsageCacheProvenance.bind(builder);
  let injected = false;
  builder.seedUsageCacheProvenance = (sessionArg, events) => {
    originalSeed(sessionArg, events);
    if (injected) return;
    injected = true;
    queueMicrotask(() => fireOmittedCacheSample(h, agentB));
  };

  await switchIntoSession(h.ctx, h.config, h.state, h.logger, 'session-b');
  await flush();
  assert.equal(String(h.state.session?.id), 'session-b');
  assert.equal(injected, true, '窗口样本已在订阅生效后投递');
  await builder.refresh();
  const values = lastStatusValues(pushes);
  assert.equal(values.inputTokens, 30, '官方累计输入包含窗口样本');
  assert.equal(values.outputTokens, 10);
  assert.equal('cacheReadTokens' in values, false, '窗口样本缺报 → 累计缓存未知');
  assert.equal('cacheWriteTokens' in values, false);
  assert.equal('cacheHitPct' in values, false);

  // 已订阅的重复事件（同一 seq 再投一次）不得把未知翻回已知。
  h.fire('session/event', agentB.session, agentB.session.events.at(-1));
  await flush();
  await builder.refresh();
  assert.equal('cacheReadTokens' in lastStatusValues(pushes), false);
});
test('回滚窗口内落盘的 usage 样本：冻结订阅继续维护，与官方投影一致', async () => {
  const h = makeHarness();
  await bindInitial(h);
  const agentA = h.agents.get('session-a')!;
  addReportedCacheSample(agentA);
  const { builder, pushes } = installUsageBuilder(h, agentA, h.state.handle!);
  builder.seedUsageCacheProvenance(
    agentA.session as unknown as SessionLike,
    agentA.session.events as unknown as Parameters<RuntimeSnapshotBuilder['seedUsageCacheProvenance']>[1],
  );
  // 回滚 enterChat seed 之后、restore 之前再投递一个缺报样本；source 订阅
  // 在冻结窗口内仍然生效（keepalive），只是不 refresh/投屏。
  const originalSeed = builder.seedUsageCacheProvenance.bind(builder);
  let injected = false;
  builder.seedUsageCacheProvenance = (sessionArg, events) => {
    originalSeed(sessionArg, events);
    if (injected) return;
    injected = true;
    queueMicrotask(() => fireOmittedCacheSample(h, agentA));
  };

  // 目标 enterChat 的首次 push 失败 → coordinator 回滚到仍活着的 source。
  const originalPush = h.state.native!.pushEvents;
  let failTargetPush = true;
  h.state.native!.pushEvents = (batch) => {
    const targetReset = batch.some(
      (event) => event.kind === 'session_reset'
        && (event.payload as { sessionId?: unknown } | undefined)?.sessionId === 'session-b',
    );
    if (failTargetPush && targetReset) {
      failTargetPush = false;
      throw new Error('target rebind push failed for rollback regression');
    }
    originalPush(batch);
  };
  await switchIntoSession(h.ctx, h.config, h.state, h.logger, 'session-b');
  await flush();
  assert.equal(String(h.state.session?.id), 'session-a', '回滚回 source');
  assert.equal(injected, true, '窗口样本在回滚 seed 之后投递');
  await builder.refresh();
  const values = lastStatusValues(pushes);
  assert.equal(values.inputTokens, 30, '官方累计包含回滚窗口样本');
  assert.equal('cacheReadTokens' in values, false);
  assert.equal('cacheWriteTokens' in values, false);
  assert.equal('cacheHitPct' in values, false);
});

test('守卫拒绝窗口内投递的 usage 样本：冻结订阅仍维护 provenance', async () => {
  const h = makeHarness();
  await bindInitial(h);
  const agentA = h.agents.get('session-a')!;
  addReportedCacheSample(agentA);
  const { builder, pushes } = installUsageBuilder(h, agentA, h.state.handle!);
  builder.seedUsageCacheProvenance(
    agentA.session as unknown as SessionLike,
    agentA.session.events as unknown as Parameters<RuntimeSnapshotBuilder['seedUsageCacheProvenance']>[1],
  );

  // 目标不在 persistence 候选内：switch 在 inputStopped 的 admission await
  // 之后拒绝并 finally 恢复输入。事件在 await 窗口内投递。
  queueMicrotask(() => fireOmittedCacheSample(h, agentA));
  await switchIntoSession(h.ctx, h.config, h.state, h.logger, 'session-missing');
  await flush();
  assert.equal(String(h.state.session?.id), 'session-a', '拒绝后仍是 source');
  await builder.refresh();
  const values = lastStatusValues(pushes);
  assert.equal(values.inputTokens, 30, '官方累计包含拒绝窗口样本');
  assert.equal('cacheReadTokens' in values, false);
  assert.equal('cacheWriteTokens' in values, false);
});

test('后台条目事件按事件自身 session 折 provenance，不被当前窗口身份污染', async () => {
  const h = makeHarness();
  await bindInitial(h);
  const agentA = h.agents.get('session-a')!;
  addReportedCacheSample(agentA);
  const { builder, pushes } = installUsageBuilder(h, agentA, h.state.handle!);
  builder.seedUsageCacheProvenance(
    agentA.session as unknown as SessionLike,
    agentA.session.events as unknown as Parameters<RuntimeSnapshotBuilder['seedUsageCacheProvenance']>[1],
  );
  // 监听器必须把事件自身 session 传给 builder；builder 的 session 依赖跟随
  // 当前窗口（B），不能用它代替事件身份。
  const originalOnEvent = builder.onEvent.bind(builder);
  let foldedSession: unknown;
  builder.onEvent = (event, sessionArg) => {
    foldedSession = sessionArg;
    return originalOnEvent(event, sessionArg);
  };
  // 切到 B 后 A 成为后台条目；事件自身身份才是 A。
  await switchIntoSession(h.ctx, h.config, h.state, h.logger, 'session-b');
  await flush();
  assert.equal(String(h.state.session?.id), 'session-b');
  addReportedCacheSample(agentA, 2);
  h.fire('session/event', agentA.session, agentA.session.events.at(-1));
  await flush();
  await builder.refresh();
  assert.equal(foldedSession, agentA.session, 'listener 传入事件自身 session，而不是当前窗口 B');
  const values = lastStatusValues(pushes);
  assert.equal(values.cacheReadTokens, 8, '后台事件按 A 的样本折，provenance 未被 B 的身份清空');
  assert.equal(values.cacheWriteTokens, 4);
});

// 合同 6b：同句柄二次 rebind（规格指定必须最先写的用例）

test('同句柄二次 rebind：切回活会话重用原句柄、零 resume、订阅零泄漏、折叠继续工作', async () => {
  const h = makeHarness();
  await bindInitial(h);
  const originalHandleA = h.state.handle!;
  // A → B（冷 resume）→ A（必须重绑、不得 resume）→ B → A（同句柄第二次 rebind）。
  await switchIntoSession(h.ctx, h.config, h.state, h.logger, 'session-b');
  await flush();
  await switchIntoSession(h.ctx, h.config, h.state, h.logger, 'session-a');
  await flush();
  assert.equal(h.resumeCalls.includes('session-a'), false, '切回活会话不得 agents.resume（合同 6a）');
  await switchIntoSession(h.ctx, h.config, h.state, h.logger, 'session-b');
  await flush();
  await switchIntoSession(h.ctx, h.config, h.state, h.logger, 'session-a');
  await flush();
  assert.equal(h.resumeCalls.filter((id) => id === 'session-a').length, 0, '同句柄两次 rebind 都不得 resume');
  assert.equal(h.state.handle, originalHandleA, '句柄身份跨两次 rebind 保持');
  // 订阅零泄漏：session/event 监听数 == 活会话表条目数（2）。
  const listenerCount = h.busCounts().get('session/event') ?? 0;
  assert.equal(listenerCount, 2, `rebind 不得泄漏订阅（现 ${listenerCount}）`);
  // 折卷继续工作：切回后 session-a 的新 durable 事件仍能折叠投递。
  const agentA = h.agents.get('session-a')!;
  const before = h.pushed.length;
  agentA.session.append({ type: 'assistant/message' });
  h.fire('session/event', agentA.session, agentA.session.events.at(-1));
  await flush();
  assert.ok(h.pushed.length > before, 'rebind 后 live 折叠投递仍工作');
});


test('AC1：切走零 cancel 零 dispose，源句柄身份跨切换保持，后台事件仍入账不投屏', async () => {
  const h = makeHarness();
  await bindInitial(h);
  const sourceHandle = h.state.handle!;
  const sourceAgent = sourceHandle.agent as unknown as FakeAgent;
  await switchIntoSession(h.ctx, h.config, h.state, h.logger, 'session-b');
  await flush();
  assert.equal(h.cancelCounts.get(sourceAgent.id) ?? 0, 0, '源回合驱动零 cancel');
  assert.deepEqual(h.disposedHandles, [], '源句柄零 dispose');
  assert.equal(h.state.handle === sourceHandle, false, '观察窗口已换到目标');
  // 后台事件：水位入账（绑定存活），但不投屏（切片内后台流不投递）。
  const before = h.pushed.length;
  sourceAgent.session.append({ type: 'assistant/message' });
  h.fire('session/event', sourceAgent.session, sourceAgent.session.events.at(-1));
  await flush();
  assert.ok(
    sessionWatermark(h.state, 'session-a') >= sourceAgent.session.seq - 1,
    '后台事件按会话入账（listener 存活）',
  );
  assert.equal(h.pushed.length, before, '后台流不投递（不串台）');
  // 切回：原句柄重绑（身份不变），重放批覆盖后台增量。
  await switchIntoSession(h.ctx, h.config, h.state, h.logger, 'session-a');
  await flush();
  assert.equal(h.state.handle, sourceHandle, '切回重绑同一句柄');
  assert.ok(
    h.pushed.some((e) => e.kind === 'session_reset' && (e.payload as { sessionId?: string }).sessionId === 'session-a'),
    '切回走整卷重放（session_reset 载荷带目标会话身份 + initialEvents）',
  );
});

// 合同 6a：表内活目标零 resume；外部 live 仍拒绝

test('合同 6a：冷目标走 agents.resume，表内活目标零 resume，外部 live 仍 target_live 拒绝', async () => {
  const h = makeHarness();
  await bindInitial(h);
  await switchIntoSession(h.ctx, h.config, h.state, h.logger, 'session-b');
  await flush();
  assert.deepEqual(h.resumeCalls, ['session-b'], '冷目标恰一次 strict resume');
  // 外部 live（host registry 有、表内无）→ fail-closed。
  const external = {
    ...h.ctx,
    get: (name: string): unknown => {
      if (name === 'sessionPersistence') {
        return {
          list: async () => [{ header: { id: 'session-x', createdAt: 1, cwd: '/tmp/workspace' } }],
        };
      }
      if (name === 'agents') {
        return {
          resume: async (opts: { resumeSessionId: string }) => {
            h.resumeCalls.push(String(opts.resumeSessionId));
            return h.handleOf(h.makeAgent('agent-x', 'session-x'));
          },
          create: async () => {
            throw new Error('create must not run');
          },
        };
      }
      return undefined;
    },
  } as unknown as Context;
  const stateWithExternalLive = {
    ...h.state,
    sessions: { ...h.state.sessions, get: () => ({}) },
  } as unknown as RuntimeState;
  stateWithExternalLive.callbacks = composeRuntimeCallbacks(external, h.config, stateWithExternalLive, h.logger);
  await switchIntoSession(external, h.config, stateWithExternalLive, h.logger, 'session-x');
  await flush();
  assert.equal(h.resumeCalls.includes('session-x'), false, 'live 但不在表内 → 不 resume（fail-closed）');
  const results = h.pushed
    .filter((e) => e.kind === 'command_result')
    .map((e) => (e.payload as { text?: string }).text ?? '');
  assert.ok(results.some((text) => /正被占用|live elsewhere/.test(text)), '外部 live 拒绝提示');
});


test('验收 4：双会话同时活、按 id 各自解析', async () => {
  const h = makeHarness();
  await bindInitial(h);
  const handleA = h.state.handle!;
  await switchIntoSession(h.ctx, h.config, h.state, h.logger, 'session-b');
  await flush();
  const handleB = h.state.handle!;
  assert.notEqual(handleA, handleB, '两个句柄并存');
  const table = (h.state as unknown as { liveSessions?: Map<string, { handle: AgentHandle }> }).liveSessions;
  assert.ok(table, '活会话表在');
  assert.equal(table!.get('session-a')!.handle, handleA, '表按 id 解析 A');
  assert.equal(table!.get('session-b')!.handle, handleB, '表按 id 解析 B');
});


test('中间态防线：切走与切回对源会话审批/提问桥零 clear()（静默 cancelled 不复活）', async () => {
  const h = makeHarness();
  await bindInitial(h);
  const clears: string[] = [];
  const approval = h.state.approvalAnswerer as unknown as { clear: () => void } | null;
  const questions = h.state.questionBridge as unknown as { clear: () => void } | null;
  assert.ok(approval !== null && questions !== null, '桥已安装');
  const approvalClear = approval!.clear.bind(approval);
  const questionClear = questions!.clear.bind(questions);
  approval!.clear = () => {
    clears.push('approval');
    approvalClear();
  };
  questions!.clear = () => {
    clears.push('question');
    questionClear();
  };
  await switchIntoSession(h.ctx, h.config, h.state, h.logger, 'session-b');
  await flush();
  await switchIntoSession(h.ctx, h.config, h.state, h.logger, 'session-a');
  await flush();
  assert.deepEqual(clears, [], '切走/切回路径零 clear()');
});


test('验收 7（fatal）：rollback 的 source 重绑再失败 → failClosed 统一 teardown 恢复终端', async () => {
  const h = makeHarness();
  await bindInitial(h);
  const agentA = h.state.handle!.agent as unknown as FakeAgent;
  let nativeDisposed = 0;
  const fatalNative: NativeBinding = {
    startTui: () => {},
    pushEvents: (batch) => {
      // 任何 session_reset 一律抛 —— 目标重放与 rollback 的 source 重放都失败
      // → fatal fail closed。
      if (batch.some((e) => e.kind === 'session_reset')) throw new Error('reset delivery failed');
      h.pushed.push(...batch);
    },
    dispose: () => {
      nativeDisposed += 1;
    },
  };
  h.state.native = fatalNative;
  await switchIntoSession(h.ctx, h.config, h.state, h.logger, 'session-b');
  await flush();
  assert.equal(h.state.disposed, true, 'fatal 必须走统一 teardown');
  assert.ok(nativeDisposed >= 1, '终端恢复（native.dispose）');
  assert.equal(h.cancelCounts.get(agentA.id) ?? 0, 1, 'teardown cancel 全部活会话句柄（含 source）');
});


test('验收 7：teardown cancel 全部活会话句柄并逐会话 flush', async () => {
  const h = makeHarness();
  await bindInitial(h);
  const agentA = h.state.handle!.agent as unknown as FakeAgent;
  await switchIntoSession(h.ctx, h.config, h.state, h.logger, 'session-b');
  await flush();
  assert.equal(h.cancelCounts.get(agentA.id) ?? 0, 0, '切走零 cancel（AC1；旧序 quiesce 在此已红）');
  const agentB = h.state.handle!.agent as unknown as FakeAgent;
  await teardown(h.state, { kind: 'disposed' }, h.logger);
  assert.equal(h.cancelCounts.get(agentA.id) ?? 0, 1, '后台会话句柄被 cancel');
  assert.equal(h.cancelCounts.get(agentB.id) ?? 0, 1, '当前会话句柄被 cancel');
  assert.ok((h.flushCounts.get('session-a') ?? 0) >= 1, '后台会话被 flush');
  assert.ok((h.flushCounts.get('session-b') ?? 0) >= 1, '当前会话被 flush');
  assert.equal(h.state.disposed, true);
});

//
// `inputStopped` is an input freeze, not a projection stop. Durable events for
// a background session must keep advancing that session's watermark and
// projection while another session is being switched in; only the batcher sink
// window gate decides whether such a batch is painted. The old global gate
// dropped them, then relied on a later SEQ GAP + full re-fold to recover.


test('P2 切换窗口（inputStopped）内后台会话 durable 事件仍入账，不投屏、不产生 SEQ GAP', async () => {
  const h = makeHarness();
  await bindInitial(h);
  await switchIntoSession(h.ctx, h.config, h.state, h.logger, 'session-b');
  await flush();
  const agentA = h.agents.get('session-a')!;
  assert.equal(sessionWatermark(h.state, 'session-a'), agentA.session.seq - 1, '切换后 A 账目在列');

  // Simulate the freeze phase: global inputStopped=true.
  h.state.inputStopped = true;
  const beforeWindow = h.pushed.length;
  h.errors.length = 0;
  agentA.session.append({ type: 'assistant/message' });
  h.fire('session/event', agentA.session, agentA.session.events.at(-1));
  await flush();
  assert.equal(
    sessionWatermark(h.state, 'session-a'),
    agentA.session.seq - 1,
    'background durable event advances A watermark during the freeze',
  );
  assert.equal(h.pushed.length, beforeWindow, 'A is background: nothing is painted');
  assert.deepEqual(h.errors, [], 'no gap is introduced');

  h.state.inputStopped = false;
  const pushedBefore = h.pushed.length;
  agentA.session.append({ type: 'assistant/message' });
  h.fire('session/event', agentA.session, agentA.session.events.at(-1));
  await flush();
  assert.equal(sessionWatermark(h.state, 'session-a'), agentA.session.seq - 1, 'watermark stays contiguous');
  assert.equal(h.pushed.length, pushedBefore, 'background batch is still not painted');
  assert.deepEqual(h.errors, [], 'no SEQ GAP recovery was needed');
});

test('切回活会话时 status_snapshot 在 session_reset 后强制重发（去重不吞首帧）', async () => {
  const h = makeHarness();
  await bindInitial(h);
  await switchIntoSession(h.ctx, h.config, h.state, h.logger, 'session-b');
  await flush();
  const statusFor = (from: number, sessionId: string): PresentationEvent[] =>
    h.pushed.slice(from).filter(
      (event) => event.kind === 'status_snapshot'
        && (event.payload as { values?: { sessionId?: string } }).values?.sessionId === sessionId,
    );
  assert.ok(statusFor(0, 'session-b').length >= 1, 'first bind pushes B status snapshot');

  await switchIntoSession(h.ctx, h.config, h.state, h.logger, 'session-a');
  await flush();
  const beforeReturn = h.pushed.length;
  await switchIntoSession(h.ctx, h.config, h.state, h.logger, 'session-b');
  await flush();
  assert.ok(
    statusFor(beforeReturn, 'session-b').length >= 1,
    'switch-back must re-send because Rust cleared its status_snapshot on session_reset',
  );
});

test('切换中 jobs 首帧不被 inputStopped 阻断，且按目标会话取数', async () => {
  const h = makeHarness();
  await bindInitial(h);

  const listCallers: string[] = [];
  const subagentCallers: string[] = [];
  const jobs = {
    list: (caller?: unknown) => {
      listCallers.push(String(caller));
      return [{
        id: 'bash-1',
        kind: 'bash',
        label: 'sleep 60',
        status: 'running',
        startedAt: Date.now() - 5_000,
        output: { total: 0, earliest: 0 },
      }];
    },
    get: () => { throw new Error('snapshot must not read job output'); },
    kill: () => 'requested' as const,
    readAt: () => ({ chunks: [], next: 0, lossy: false }),
    events: { subscribe: () => () => undefined },
    attachController: () => () => undefined,
  };
  const subagents = {
    listDescendants: async (caller?: unknown) => {
      subagentCallers.push(String(caller));
      return [{
        kind: 'child' as const,
        id: 'child-1',
        activity: 'running' as const,
        hasChildren: false,
        mode: 'continuable' as const,
        label: 'helper',
        parentId: 'session-b',
        depth: 1,
      }];
    },
    interrupt: () => undefined,
  };
  const agentB = h.agents.get('session-b')!;
  agentB.ctx = {
    get: (name: string) => (name === 'jobs' ? jobs : name === 'subagents' ? subagents : undefined),
    on: () => () => false,
  } as never;

  const seen: Array<{ sessionId?: string; inputStopped: boolean; initial?: boolean }> = [];
  h.state.native = {
    startTui: () => {},
    pushEvents: (batch) => {
      for (const event of batch) {
        if (event.kind !== 'work_surface_snapshot') continue;
        const payload = event.payload as { sessionId?: string; initial?: boolean };
        seen.push({
          sessionId: payload.sessionId,
          inputStopped: h.state.inputStopped,
          initial: payload.initial,
        });
      }
      h.pushed.push(...batch);
    },
    dispose: () => {},
  } as NativeBinding;

  await switchIntoSession(h.ctx, h.config, h.state, h.logger, 'session-b');
  await flush();

  const first = seen.find((entry) => entry.sessionId === 'session-b' && entry.initial === true);
  assert.ok(first, 'the target receives its initial work-surface snapshot');
  assert.equal(first!.inputStopped, true, 'initial refresh runs during the bind freeze');
  assert.deepEqual(listCallers, ['session-b'], 'jobs are read with the target session caller');
  assert.deepEqual(subagentCallers, ['session-b'], 'subagents are read with the target session caller');
  const snapshot = h.pushed.find(
    (event) => event.kind === 'work_surface_snapshot'
      && (event.payload as { sessionId?: string }).sessionId === 'session-b',
  );
  assert.equal(
    (snapshot!.payload as { jobs: Array<{ label: string }> }).jobs[0]!.label,
    'sleep 60',
    'the running background command reaches the Tasks snapshot',
  );
  assert.equal(
    (snapshot!.payload as { subagents: Array<{ id: string }> }).subagents[0]!.id,
    'child-1',
    'the running subagent reaches the same session-scoped first snapshot',
  );
});


test('P2-2：冷目标 enterChat 失败且 dispose 也失败 → 传播的仍是原 enterChat 错误，清理错误单独留痕', async () => {
  const h = makeHarness();
  await bindInitial(h);

  // 目标冷句柄的 `session_reset` 投递抛错（enterChat 相位失败）；源 session-a
  // 的投递照常（rollback 成功 → 分层恰是 rolled-back，错误落在 outcome.error）。
  // 投递事件按**agent id** 盖章（`sessionResetEvent(agent.id, ...)`），故这里
  // 用 resume 回来的句柄身份过滤，不写死 id。
  const targetPushFailure = 'target enterChat failed';
  let targetSessionId: string | undefined;
  h.state.native = {
    startTui: () => {},
    pushEvents: (batch) => {
      if (
        targetSessionId !== undefined &&
        batch.some((event) => event.kind === 'session_reset' && event.sessionId === targetSessionId)
      ) {
        throw new Error(targetPushFailure);
      }
      h.pushed.push(...batch);
    },
    dispose: () => {},
  } as NativeBinding;

  // 冷目标句柄的 dispose 也失败（清理错误）。
  const cleanupFailure = 'cold handle dispose failed';
  let disposeAttempts = 0;
  const realGet = h.ctx.get.bind(h.ctx);
  (h.ctx as unknown as { get(name: string): unknown }).get = (name: string): unknown => {
    const seam = realGet(name) as Record<string, unknown> | undefined;
    if (name !== 'agents' || seam === undefined) return seam;
    const resume = seam.resume as (opts: { resumeSessionId: string }) => Promise<unknown>;
    return {
      ...seam,
      resume: async (opts: { resumeSessionId: string }) => {
        const handle = (await resume(opts)) as { dispose: () => Promise<void> };
        targetSessionId = opts.resumeSessionId;
        handle.dispose = async () => {
          disposeAttempts += 1;
          throw new Error(cleanupFailure);
        };
        return handle;
      },
    };
  };

  h.errors.length = 0;
  await switchIntoSession(h.ctx, h.config, h.state, h.logger, 'session-b');
  await flush();

  assert.notEqual(targetSessionId, undefined, '冷目标确实经 resume 建立（投递过滤有基准）');
  assert.equal(disposeAttempts, 1, '相位内自助清理确实尝试过 dispose');
  const rollbackLine = h.errors.find((line) => line.includes('in-process switch rolled back'));
  assert.ok(rollbackLine !== undefined, `rollback 有日志：${JSON.stringify(h.errors)}`);
  assert.ok(
    rollbackLine!.includes(targetPushFailure),
    `rollback 的 error 是原 enterChat 错误（清理失败不得顶替）：${rollbackLine}`,
  );
  assert.ok(
    !rollbackLine!.includes(cleanupFailure),
    `清理错误不得出现在 rollback 的原因位：${rollbackLine}`,
  );
  assert.ok(
    h.errors.some((line) => line.includes('cold target cleanup failed') && line.includes(cleanupFailure)),
    `清理错误以自身身份留痕（不吞）：${JSON.stringify(h.errors)}`,
  );
});

//
// Source- hypothesis (direction): pushModelDetail
// awaits resolveCapability and then pushes with the CURRENT window address, so
// a capability probe that began on A can land on B after a real switch. This
// test drives the actual switch path and a deferred capability (no timer); the
// stale old-window result must be rejected before any push while a normal
// current-window completion keeps the exact address and full raw payload.

test('pushModelDetail：真实切换后迟到的旧窗口 capability 不落新会话；当前窗口成功保留完整载荷', async () => {
  const h = makeHarness();
  // This test deliberately avoids timer sleeps: the deferred capability and
  // microtask drain are the whole ordering mechanism.
  const drainMicrotasks = async (): Promise<void> => {
    for (let i = 0; i < 8; i += 1) await Promise.resolve();
  };
  h.state.callbacks = composeRuntimeCallbacks(h.ctx, h.config, h.state, h.logger);
  assert.equal(
    await enterChat(h.ctx, h.config, h.state, h.logger, h.handleOf(h.agents.get('session-a')!), true),
    true,
  );
  await drainMicrotasks();
  assert.equal(String(h.state.session?.id), 'session-a');

  let releaseOld!: (value: { inputModalities?: readonly string[] }) => void;
  const oldCapability = new Promise<{ inputModalities?: readonly string[] }>((resolve) => {
    releaseOld = resolve;
  });
  let oldStarted = false;
  const llm = {
    resolveModelInfo: async (provider: string, model: string): Promise<{ inputModalities?: readonly string[] }> => {
      if (provider === 'old-provider' && model === 'old-model') {
        oldStarted = true;
        return oldCapability;
      }
      return { inputModalities: ['image'] };
    },
  };
  const ctxWithLlm = {
    ...h.ctx,
    get: (name: string): unknown => (name === 'llm' ? llm : h.ctx.get(name)),
  } as unknown as Context;

  withTestAgentModel(h.state.handle!, modelRef('old-provider', 'old-model'));
  const stale = pushModelDetail(ctxWithLlm, h.state, 'old-provider', 'old-model');
  for (let i = 0; i < 10 && !oldStarted; i += 1) await Promise.resolve();
  assert.equal(oldStarted, true, 'old capability probe started before the switch');
  assert.equal(
    h.pushed.some((event) => event.kind === 'model_detail'
      && (event.payload as { provider?: string }).provider === 'old-provider'),
    false,
    'old capability is still pending, nothing pushed yet',
  );

  // Real binding change while the old capability is in flight.
  await switchIntoSession(ctxWithLlm, h.config, h.state, h.logger, 'session-b');
  await drainMicrotasks();
  assert.equal(String(h.state.session?.id), 'session-b');

  releaseOld({ inputModalities: ['image'] });
  await stale;
  const staleEvents = h.pushed.filter((event) => event.kind === 'model_detail'
    && (event.payload as { provider?: string }).provider === 'old-provider');
  assert.equal(
    staleEvents.length,
    0,
    `stale old-window model_detail must not land in new session: ${JSON.stringify(staleEvents)}`,
  );

  // Normal current-window completion: exact address and unchanged raw payload.
  withTestAgentModel(h.state.handle!, { current: { provider: 'current-provider', model: 'current-model', reasoningEffort: 'high' } });
  h.state.modelCatalogRevision = 7;
  const before = h.pushed.length;
  await pushModelDetail(ctxWithLlm, h.state, 'current-provider', 'current-model');
  const current = h.pushed.slice(before).filter((event) => event.kind === 'model_detail');
  assert.equal(current.length, 1, 'normal current-window completion pushes exactly one model_detail');
  assert.equal(current[0]!.sessionId, 'session-b', 'model_detail carries the exact current session address');
  assert.deepEqual(current[0]!.payload, {
    provider: 'current-provider',
    model: 'current-model',
    capability: 'supported',
    revision: 7,
    reasoningEffort: 'high',
  }, 'model_detail keeps the full raw payload and current selection read');
});


type ModelRef = import('./helpers/window.js').ModelFixture;

function modelRef(provider: string, model: string, reasoningEffort?: string): ModelRef {
  return {
    current: { provider, model, ...(reasoningEffort === undefined ? {} : { reasoningEffort }) },
    assembled: undefined,
  };
}

function llmCtx(
  h: Harness,
  resolveCallConfig: (route: { provider: string; model: string }) => Promise<{ provider: string; model: string; reasoningEffort?: string }>,
): Context {
  return {
    ...h.ctx,
    get: (name: string): unknown => {
      if (name === 'llm') return {
        listProviders: () => [{ id: 'provider-a' }, { id: 'provider-b' }],
        listModels: async () => [{ id: 'model-new' }, { id: 'model-z' }],
        resolveModelInfo: async () => ({}),
        resolveCallConfig,
      };
      return h.ctx.get(name);
    },
  } as unknown as Context;
}

test('per-session model ownership: A/B keep their own selections and handles; changing B never touches A', async () => {
  const h = makeHarness();
  h.state.callbacks = composeRuntimeCallbacks(h.ctx, h.config, h.state, h.logger);
  const agentA = h.agents.get('session-a')!;
  const agentB = h.agents.get('session-b')!;
  const handleA = h.handleOf(agentA);
  const handleB = h.handleOf(agentB);
  const refA = modelRef('provider-a', 'model-x');
  withTestAgentModel(handleA, refA);
  const refB = modelRef('provider-b', 'model-y');

  assert.equal(await enterChat(h.ctx, h.config, h.state, h.logger, handleA, true), true);
  const entryA = liveTableOf(h.state).get('session-a')!;
  // B is another opened live session with its own stable ref/handle.
  ensureLiveEntry(h.state, withTestAgentModel(handleB, refB));
  const entryB = liveTableOf(h.state).get('session-b')!;

  await switchIntoSession(h.ctx, h.config, h.state, h.logger, 'session-b');
  await flush();
  assert.equal(h.state.session?.id, 'session-b');
  assert.deepEqual(activeModelSelectionOf(h.state), refB.current, 'B window reads B selection');
  assert.equal(entryA.handle, handleA, 'A handle never replaced by a switch');
  assert.equal(entryB.handle, handleB, 'B handle never replaced by a switch');

  // Change B in place. A's ref is not reconfigured.
  const ctxB = llmCtx(h, async (route) => ({ provider: route.provider, model: route.model }));
  applyModelSelection(ctxB, h.state, h.logger, 'provider-b', 'model-z', undefined, h.state.modelCatalogRevision);
  await windowOf(h.state)!.submitLane.whenIdle();
  assert.deepEqual(refB.current, { provider: 'provider-b', model: 'model-z' });
  assert.deepEqual(refA.current, { provider: 'provider-a', model: 'model-x' });

  await switchIntoSession(h.ctx, h.config, h.state, h.logger, 'session-a');
  await flush();
  assert.equal(h.state.session?.id, 'session-a');
  assert.deepEqual(activeModelSelectionOf(h.state), refA.current);
  assert.deepEqual(refA.current, { provider: 'provider-a', model: 'model-x' }, 'A->B->A restores X');
  assert.deepEqual(refB.current, { provider: 'provider-b', model: 'model-z' }, 'B keeps its own Y->Z');
  assert.equal(entryA.handle, handleA);
  assert.equal(h.state.handle, handleA);
});

test('pending model apply admitted in A is dropped at delivery after switching to B (no B write, no B toast)', async () => {
  const h = makeHarness();
  h.state.callbacks = composeRuntimeCallbacks(h.ctx, h.config, h.state, h.logger);
  const handleA = h.handleOf(h.agents.get('session-a')!);
  const handleB = h.handleOf(h.agents.get('session-b')!);
  const refA = modelRef('provider-a', 'model-x');
  withTestAgentModel(handleA, refA);
  const refB = modelRef('provider-b', 'model-y');
  await enterChat(h.ctx, h.config, h.state, h.logger, handleA, true);
  ensureLiveEntry(h.state, withTestAgentModel(handleB, refB));

  let release!: () => void;
  const gate = new Promise<void>((resolve) => { release = resolve; });
  let started = false;
  const ctxDeferred = llmCtx(h, async (route) => {
    started = true;
    await gate;
    return { provider: route.provider, model: route.model };
  });
  applyModelSelection(ctxDeferred, h.state, h.logger, 'provider-a', 'model-new', undefined, h.state.modelCatalogRevision);
  for (let i = 0; i < 10 && !started; i += 1) await Promise.resolve();
  assert.equal(started, true, 'A apply entered resolveCallConfig before the switch');

  await switchIntoSession(h.ctx, h.config, h.state, h.logger, 'session-b');
  await flush();
  const before = h.pushed.length;
  release();
  await windowOf(h.state)!.submitLane.whenIdle();
  await flush();

  assert.deepEqual(refA.current, { provider: 'provider-a', model: 'model-x' }, 'stale A apply never writes A ref');
  assert.deepEqual(refB.current, { provider: 'provider-b', model: 'model-y' }, 'stale A apply never writes B ref');
  const leaked = h.pushed.slice(before).filter((event) => event.kind === 'command_result');
  assert.deepEqual(leaked, [], 'old-window apply failure is not painted into B');
});

test('model_detail capability probe cannot land after the same window selects a newer model', async () => {
  const h = makeHarness();
  h.state.callbacks = composeRuntimeCallbacks(h.ctx, h.config, h.state, h.logger);
  const handleA = h.handleOf(h.agents.get('session-a')!);
  const refA = modelRef('provider-a', 'model-x');
  withTestAgentModel(handleA, refA);
  await enterChat(h.ctx, h.config, h.state, h.logger, handleA, true);
  await flush();
  const beforeProbe = h.pushed.length;

  let release!: (value: { inputModalities?: readonly string[] }) => void;
  let started = false;
  const gate = new Promise<{ inputModalities?: readonly string[] }>((resolve) => { release = resolve; });
  const ctxOld = llmCtx(h, async () => ({ provider: 'provider-a', model: 'model-x' }));
  (ctxOld as unknown as { get(name: string): unknown }).get = (name: string): unknown => name === 'llm'
    ? {
        resolveModelInfo: async () => {
          started = true;
          return gate;
        },
      }
    : h.ctx.get(name);

  const stale = pushModelDetail(ctxOld, h.state, 'provider-a', 'model-x');
  for (let i = 0; i < 10 && !started; i += 1) await Promise.resolve();
  assert.equal(started, true);

  refA.current = { provider: 'provider-a', model: 'model-y' };
  release({ inputModalities: ['image'] });
  await stale;
  assert.equal(
    h.pushed.slice(beforeProbe).some((event) => event.kind === 'model_detail'
      && (event.payload as { provider?: string; model?: string }).model === 'model-x'),
    false,
    'stale route capability does not overwrite the newer selection detail',
  );
});

test('failed switch rollback keeps both per-session selections and handles intact', async () => {
  const h = makeHarness();
  h.state.callbacks = composeRuntimeCallbacks(h.ctx, h.config, h.state, h.logger);
  const agentA = h.agents.get('session-a')!;
  const agentB = h.agents.get('session-b')!;
  const handleA = h.handleOf(agentA);
  const handleB = h.handleOf(agentB);
  const refA = modelRef('provider-a', 'model-x');
  withTestAgentModel(handleA, refA);
  const refB = modelRef('provider-b', 'model-y');
  await enterChat(h.ctx, h.config, h.state, h.logger, handleA, true);
  ensureLiveEntry(h.state, withTestAgentModel(handleB, refB));

  const goodPush = h.state.native!.pushEvents.bind(h.state.native);
  h.state.native = {
    startTui: () => {},
    pushEvents: (batch) => {
      if (batch.some((event) => event.kind === 'session_reset'
        && (event.payload as { sessionId?: string } | undefined)?.sessionId === agentB.session.id)) {
        throw new Error('controlled B bind failure');
      }
      goodPush(batch);
    },
    dispose: () => {},
  };

  await switchIntoSession(h.ctx, h.config, h.state, h.logger, 'session-b');
  await flush();
  assert.equal(h.state.disposed, false, 'recoverable failure stays in-process');
  assert.equal(h.state.session?.id, 'session-a', 'rolled back to A');
  assert.equal(liveTableOf(h.state).get('session-a')!.handle, handleA);
  assert.equal(liveTableOf(h.state).get('session-b')!.handle, handleB);
  assert.deepEqual(refA.current, { provider: 'provider-a', model: 'model-x' });
  assert.deepEqual(refB.current, { provider: 'provider-b', model: 'model-y' });
  assert.deepEqual(activeModelSelectionOf(h.state), refA.current);

  // Restore delivery and switch again: the failed target was observation-only,
  // its survival state (including the model ref) is still usable.
  h.state.native = { startTui: () => {}, pushEvents: goodPush, dispose: () => {} };
  await switchIntoSession(h.ctx, h.config, h.state, h.logger, 'session-b');
  await flush();
  assert.equal(h.state.session?.id, 'session-b');
  assert.deepEqual(activeModelSelectionOf(h.state), refB.current);
  assert.equal(liveTableOf(h.state).get('session-b')!.handle, handleB);
});

test('snapshot builder permission dependency follows the captured entry, not the current window', async () => {
  const h = makeHarness();
  h.state.callbacks = composeRuntimeCallbacks(h.ctx, h.config, h.state, h.logger);
  const agentA = h.agents.get('session-a')!;
  const agentB = h.agents.get('session-b')!;
  const seenSessions: string[] = [];
  const permissionCtx = {
    ...h.ctx,
    get: (name: string): unknown => {
      if (name !== 'permissionPresets') return h.ctx.get(name);
      return {
        current: (session: { id?: string }) => {
          seenSessions.push(String(session.id));
          return session.id === 'session-a' ? 'plan' : 'workspace-write';
        },
        resolve: () => ({ sandbox: 'read-only' }),
        optionOf: () => ({ name: 'Plan' }),
      };
    },
  } as unknown as Context;
  await enterChat(permissionCtx, h.config, h.state, h.logger,
    withTestAgentModel(h.handleOf(agentA), modelRef('provider-a', 'model-x')), true);
  const entryA = liveTableOf(h.state).get('session-a')!;
  ensureLiveEntry(h.state, withTestAgentModel(h.handleOf(agentB), modelRef('provider-b', 'model-y')));
  await switchIntoSession(h.ctx, h.config, h.state, h.logger, 'session-b');
  await flush();
  assert.equal(h.state.session?.id, 'session-b');

  const before = seenSessions.length;
  await entryA.snapshotBuilder!.refresh();
  const backgroundCalls = seenSessions.slice(before);
  assert.ok(backgroundCalls.includes('session-a'), 'A builder reads A permission session');
  assert.equal(backgroundCalls.includes('session-b'), false, 'A builder never borrows the current window permission');
});

test('window fixture: explicit null clears the window; omitted fields create/keep one', async () => {
  const h = makeHarness();
  const agent = h.agents.get('session-a')!;
  bindTestWindow(h.state, { session: agent.session, handle: h.handleOf(agent) });
  assert.equal(h.state.activeSessionId, 'session-a');
  assert.equal(liveTableOf(h.state).size, 1);

  bindTestWindow(h.state, { session: null });
  assert.equal(h.state.activeSessionId, null, 'explicit null clears the selector');
  assert.equal(liveTableOf(h.state).size, 0, 'explicit null removes the entry');
  assert.equal(h.state.session, null);
  assert.equal(h.state.handle, null);
  assert.equal(activeModelSelectionOf(h.state), undefined);

  // Omitted session/handle is not a clear: a test that only updates a
  // per-entry field still gets a usable stub window.
  bindTestWindow(h.state, { configStore: { readSessionList: () => ({}) } });
  assert.equal(h.state.activeSessionId, 'session-test');
  assert.equal(liveTableOf(h.state).size, 1);
  assert.ok(h.state.configStore !== null);
});

test('resume action scopes recovery to the accepted window and returns a receipt only after commit', { timeout: 4000 }, async () => {
  const h = makeHarness();
  await bindInitial(h);
  const onAction = h.state.callbacks!.onAction;
  const origin = () => ({ ...h.state.deliveredWindow!, pane: 'main' as const });
  const windows = new Map<number, ReturnType<typeof origin>>();
  const requestResync = (sessionId: string, generation: number) => {
    if (!windows.has(generation)) {
      windows.set(generation, { sessionId, generation, instance: liveTableOf(h.state).get(sessionId)!.instance, pane: 'main' });
    }
    onAction({ type: 'resync', sessionId, generation, fromSeq: 0, origin: windows.get(generation)! });
  };
  const resyncs = () => h.pushed.filter((event) => event.kind === 'resync');
  const native = h.state.native!;
  const goodPush = native.pushEvents.bind(native);
  let attemptedBindReplies: (string | undefined)[] | undefined;
  let failAfterEnqueue = true;
  let resolveReceipt: ((event: PresentationEvent) => void) | undefined;
  const nextReceipt = () => new Promise<PresentationEvent>((resolve) => { resolveReceipt = resolve; });
  native.pushEvents = (batch) => {
    if (failAfterEnqueue && h.state.deliveredWindow?.sessionId === 'session-b') {
      failAfterEnqueue = false;
      throw new Error('fault after target replay enqueue');
    }
    const preparingB = batch.some((event) => event.kind === 'session_reset'
      && event.sessionId === 'session-b');
    if (preparingB && attemptedBindReplies === undefined) {
      const before = resyncs().length;
      requestResync('session-a', 0);
      requestResync('session-b', 1);
      attemptedBindReplies = resyncs().slice(before).map((event) => event.sessionId);
    }
    goodPush(batch);
    const receipt = batch.find((event) => event.kind === 'resume_complete');
    if (receipt !== undefined) resolveReceipt?.(receipt);
  };

  const source = origin();
  h.state.restartBusy = true;
  const busy = nextReceipt();
  onAction({ type: 'resume-apply', requestId: 'busy', origin: source, sessionId: 'session-b' });
  assert.deepEqual((await busy).payload, {
    requestId: 'busy', rejected: true, sourceInstance: source.instance, sourceGeneration: source.generation,
  });
  h.state.restartBusy = false;
  const rolledBack = nextReceipt();
  onAction({ type: 'resume-apply', requestId: 'resume-1', origin: origin(), sessionId: 'session-b' });
  assert.deepEqual((await rolledBack).payload, {
    requestId: 'resume-1', rejected: true, sourceInstance: source.instance, sourceGeneration: source.generation,
  });
  assert.deepEqual(attemptedBindReplies, ['session-a'],
    'the preparing target cannot claim the delivered source window');
  assert.equal(h.state.session?.id, 'session-a');
  assert.ok(h.pushed.some((event) => event.kind === 'session_reset' && event.sessionId === 'session-b'));

  const before = resyncs().length;
  requestResync('session-a', 0);
  requestResync('session-b', 1);
  assert.equal(resyncs().length, before, 'both old windows are rejected');
  requestResync('session-a', 2);
  assert.equal(resyncs().length, before + 1);

  const succeeded = nextReceipt();
  onAction({ type: 'resume-apply', requestId: 'resume-2', origin: origin(), sessionId: 'session-b' });
  assert.deepEqual((await succeeded).payload, { requestId: 'resume-2', ...h.state.deliveredWindow });
  const recent = h.pushed.filter((event) => event.kind === 'session_reset' && event.sessionId === 'session-b').at(-1);
  assert.equal((recent?.payload as Record<string, unknown>)?.resumeRequestId, 'resume-2');

  const session = h.agents.get('session-b')!.session;
  session.append({ type: 'user/message' }); // A missed host firehose notification.
  session.append({ type: 'user/message' });
  h.fire('session/event', session, session.events.at(-1));
  await flush();
  const hostSnapshot = resyncs().at(-1);
  assert.equal(hostSnapshot?.sessionId, 'session-b');
  assert.equal((hostSnapshot?.payload as Record<string, unknown>).origin, 'host-gap');
  assert.equal((hostSnapshot?.payload as Record<string, unknown>).generation, 3);
  assert.equal((hostSnapshot?.payload as Record<string, unknown>).lastSeq, 2);

  const rejected = nextReceipt();
  onAction({ type: 'resume-apply', requestId: 'resume-3', origin: origin(), sessionId: '' });
  assert.deepEqual((await rejected).payload, {
    requestId: 'resume-3', rejected: true, sourceInstance: origin().instance, sourceGeneration: 3,
  });
  await teardown(h.state, { kind: 'disposed' }, h.logger);
});

for (const source of ['live', 'released', 'releasing'] as const) {
  for (const failure of ['direct', 'begin', 'chunk', 'seal', 'throw', 'retry'] as const) {
    const count = failure === 'direct' ? 2048 : 2049;
    test(`native rollback: ${source} source, ${count} rows, ${failure}`, async (t) => {
      const h = makeHarness();
      const native = loadAddon();
      native.startTui({ initialEvents: [], onAction: () => {} });
      t.after(() => teardown(h.state, { kind: 'disposed' }, h.logger).then(() => {}));
      h.agents.get('session-a')!.session.events[0]!.data = { content: 'source' };
      const target = h.agents.get('session-b')!.session;
      target.seq = count;
      target.events = Array.from({ length: count }, (_, seq) => ({ seq, type: 'user/message', data: { content: String(seq) } }));
      bindSessionRelease(h.ctx, h.state, h.logger);
      h.state.sessions!.flush = async () => true;
      const stop = () => h.listeners('workspace/session-stop')[0]!({ sessionIds: ['session-a'] });
      let stopping: unknown;
      let resets = 0;
      let begun = 0;
      let aborted = 0;
      let direct = 0;
      h.state.native = {
        ...native,
        pushEvents(batch) {
          if (batch[0]?.kind === 'session_reset' && batch[0].sessionId === target.id) {
            resets++;
            if (source === 'releasing' && resets === 1) stopping = stop();
            if (failure === 'direct') {
              direct = batch.filter(event => !event.control).length;
              throw new Error('direct push refused');
            }
          }
          native.pushEvents(batch);
          h.pushed.push(...batch);
        },
        beginHistoryBatch(...args) {
          begun++;
          if (failure === 'begin') return 'stale';
          return native.beginHistoryBatch!(...args);
        },
        pushHistoryChunk(...args) {
          if (failure === 'throw') throw new Error('chunk send failed');
          if (failure === 'chunk' || (failure === 'retry' && begun === 1)) return 'foreign-frame';
          return native.pushHistoryChunk!(...args);
        },
        sealHistoryBatch(...args) {
          if (failure === 'seal') return 'superseded';
          return native.sealHistoryBatch!(...args);
        },
        cancelHistoryBatch() {
          if (begun > 0) aborted++;
          return native.cancelHistoryBatch!();
        },
      };
      await bindInitial(h);
      if (source === 'released') await stop();
      h.pushed.length = 0;
      const receipt = await switchIntoSession(h.ctx, h.config, h.state, h.logger, target.id);
      await stopping;
      const committed = failure === 'retry';
      const id = committed ? target.id : 'session-a';
      const generation = committed ? 1 : source === 'released' && failure === 'direct' ? 0 : 2;
      assert.equal(direct, failure === 'direct' ? count : 0, h.errors.join('\n'));
      assert.equal(resets, failure === 'throw' || failure === 'direct' ? 1 : 2, h.errors.join('\n'));
      assert.equal(aborted, committed || failure === 'throw' ? 1 : failure === 'direct' ? 0 : 2);
      assert.equal(receipt?.targetSessionId, committed ? id : undefined);
      assert.equal(sessionWatermark(h.state, target.id), committed ? count - 1 : -1);
      assert.equal(h.state.deliveredWindow?.sessionId, id, h.errors.join('\n'));
      assert.equal(h.state.deliveredWindow?.generation, generation, h.errors.join('\n'));
      assert.equal(h.state.activeSessionId, source === 'live' || committed ? id : null);
      assert.equal(h.state.releasedWindow?.sessionId, source === 'live' || committed ? undefined : id);
      const unlock = h.pushed.filter(event => event.kind === 'input_unlock');
      assert.deepEqual(unlock.map(event => event.sessionId), [id]);
      if (source !== 'live' && !committed && generation !== 0) {
        assert.ok(h.pushed.some(event => event.kind === 'session_released' && event.sessionId === id
          && h.pushed.indexOf(event) < h.pushed.indexOf(unlock[0]!)));
      }
      await t.waitFor(() => {
        const stats = native.debugStats!();
        assert.equal(stats.tuiSessionId, id);
        assert.equal(stats.tuiGeneration, generation);
        if (committed) assert.equal(stats.tuiAppliedSeq, count - 1);
      });
    });
  }
}
