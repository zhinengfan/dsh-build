import { pickerObservation, pickerProjections } from './helpers/resume-picker.js';
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { format } from 'node:util';
import type { Context, Logger } from '@deepseek-ai/cordis';
import type { AgentHandle, AgentRegistry } from '@deepseek-ai/dsh-agent';
import { SessionSeq } from '@deepseek-ai/dsh-session';
import type {} from '@deepseek-ai/dsh-session-title';
import type { SettingsPathOp } from '@deepseek-ai/dsh-settings';
import { Config, composeRuntimeCallbacks, handleAction } from '../src/index.js';
import { UserSettingsLayer } from '../src/config/user-settings.js';
import type { SessionListState } from '../src/config/user-settings.js';
import { ConfigStore } from '../src/config/scopes.js';
import { enterChat, enterStartupSession } from '../src/lifecycle.js';
import { disposeChatBindings } from '../src/runtime/live-entry.js';
import { claimOrCreateAgent, newSessionFromCommand, recordSessionOpened } from '../src/runtime/session-startup.js';
import { switchIntoSession, transitionToFork } from '../src/runtime/session-transition.js';
import { AgentTransitionCoordinator } from '../src/runtime/agent-transition.js';
import type { RuntimeState } from '../src/runtime/state.js';
import { RuntimeSnapshotBuilder } from '../src/runtime/snapshot.js';
import type { SessionEventLike, SessionLike } from '../src/runtime/snapshot.js';
import type { NativeBinding, PluginConfig, PresentationEvent, TuiAction } from '../src/types.js';
import { testAgentModel, adoptLegacyWindow, bindTestWindow, windowOf } from './helpers/window.js';

const settle = () => new Promise<void>((resolve) => setImmediate(resolve));

function settingsHarness(initial: SessionListState = {}) {
  let live = structuredClone(initial);
  let revision = 7;
  let readError = false;
  let readCount = 0;
  // 模拟宿主 describe() 那一刻不返回本条目（例如 fiber 处于过渡态）：
  // 此时拿不到 revision，宿主 write 的 expected 守卫会被跳过。
  let descriptorHidden = false;
  const failures: unknown[] = [];
  const warnings: string[] = [];
  const calls: { ns: string; ops: readonly SettingsPathOp[]; revision?: number }[] = [];
  const logger = {
    info: () => {}, debug: () => {}, error: () => {},
    warn: (...args: unknown[]) => warnings.push(format(...args)),
  } as unknown as Logger;
  const settings = {
    describe: () => (descriptorHidden ? [] : [{ ns: 'dsh-build', revision }]),
    update: async () => { throw new Error('sessionList must use mutate, never update'); },
    mutate: async (ns: string, ops: readonly SettingsPathOp[], expectedRevision?: number) => {
      calls.push({ ns, ops: structuredClone(ops), revision: expectedRevision });
      const failure = failures.shift();
      if (failure !== undefined) {
        revision += 1;
        throw typeof failure === 'function' ? failure() : failure;
      }
      assert.equal(expectedRevision, revision, 'host write uses the current revision');
      for (const op of ops) {
        assert.ok(op.op === 'set' || op.op === 'unset');
        assert.equal(op.path[0], 'sessionList');
        if (op.op === 'set') {
          assert.equal(op.path.length, 3);
          assert.ok(['lastOpenedAt', 'lastSeenSeq', 'forkSourceId'].includes(op.path[2]!), 'reserved/unknown fields never written');
          const [, id, field] = op.path as [string, string, 'lastOpenedAt' | 'lastSeenSeq' | 'forkSourceId'];
          live = { ...live, [id]: { ...live[id], [field]: op.value } };
        } else {
          // cleanup unsets a whole entry (never a leaf field).
          assert.equal(op.path.length, 2);
          const [, id] = op.path as [string, string];
          const { [id]: _removed, ...rest } = live;
          live = rest;
        }
      }
      revision += 1;
    },
  };
  const config = {
    batchDelayMs: 1,
    sessionList: { get: () => {
      readCount += 1;
      if (readError) throw new Error('read unavailable');
      return live;
    } },
  } as unknown as PluginConfig;
  const ctx = { settings } as unknown as Context;
  const layer = new UserSettingsLayer(ctx, config, logger);
  const store = new ConfigStore(layer, () => '/unused-project-overlay');
  return {
    config, ctx, settings, layer, store, logger, calls, failures, warnings,
    get live() { return live; }, get reads() { return readCount; },
    failReads: () => { readError = true; },
    hideDescriptor: () => { descriptorHidden = true; },
    showDescriptor: () => { descriptorHidden = false; },
  };
}

test('sessionList schema roundtrip is volatile, accepts empty baseline and reserves missingSince without pin keys', () => {
  const input = { a: { lastOpenedAt: 42, lastSeenSeq: -1, missingSince: 77, forkSourceId: 'source' } };
  const resolved = Config({ sessionList: input });
  const schema = Config.dict!.sessionList!;
  assert.equal(schema.meta.volatile, true);
  assert.deepEqual(Object.keys(schema.inner!.dict!).sort(), ['forkSourceId', 'lastOpenedAt', 'lastSeenSeq', 'missingSince']);
  const layer = new UserSettingsLayer({} as Context, resolved as unknown as PluginConfig);
  assert.deepEqual(layer.readSessionList(), input);
  assert.deepEqual(new UserSettingsLayer({} as Context, Config({}) as unknown as PluginConfig).readSessionList(), {});
  for (const entry of [{ lastOpenedAt: -1 }, { lastSeenSeq: -2 }, { lastSeenSeq: 0.5 }, { lastOpenedAt: Infinity }, { forkSourceId: '' }]) {
    assert.throws(() => Config({ sessionList: { bad: entry } }));
  }
});

test('sessionList APIs read one snapshot in bulk and return detached preferences from only the user layer', () => {
  const h = settingsHarness({ a: { lastOpenedAt: 10 }, b: { lastSeenSeq: 0 } });
  assert.deepEqual(h.store.readSessionList(), { a: { lastOpenedAt: 10 }, b: { lastSeenSeq: 0 } });
  assert.equal(h.reads, 1, 'bulk read resolves the volatile ref once');
  assert.equal(h.store.readSessionListEntry('a')?.lastOpenedAt, 10);
  assert.equal(h.store.readSessionListEntry('unknown'), undefined);
  const copy = h.store.readSessionList()!;
  copy.a!.lastOpenedAt = 999;
  assert.equal(h.live.a!.lastOpenedAt, 10, 'caller mutation does not change settings');
});

test('opened and seen mutate leaf paths with revision, preserving unrelated ids and reserved missingSince', async () => {
  const h = settingsHarness({ 'a.b': { missingSince: 77, lastSeenSeq: -1 }, other: { lastOpenedAt: 5 } });
  assert.equal(await h.store.writeSessionOpened('a.b', 123), true);
  assert.equal(await h.store.writeSessionSeen('a.b', 0), true);
  assert.deepEqual(h.calls, [
    { ns: 'dsh-build', ops: [{ op: 'set', path: ['sessionList', 'a.b', 'lastOpenedAt'], value: 123 }], revision: 7 },
    { ns: 'dsh-build', ops: [{ op: 'set', path: ['sessionList', 'a.b', 'lastSeenSeq'], value: 0 }], revision: 8 },
  ]);
  assert.deepEqual(h.live, { 'a.b': { missingSince: 77, lastSeenSeq: 0, lastOpenedAt: 123 }, other: { lastOpenedAt: 5 } });
  assert.ok(h.calls.every(({ ops }) => ops.every((op) => !op.path.includes('missingSince'))));
});

test('fork source shares the guarded leaf writes and never replaces an established direct source', async () => {
  const h = settingsHarness({
    child: { lastOpenedAt: 5 },
    peer: { lastSeenSeq: 7 },
    stale: { lastOpenedAt: CLEANUP_NOW - 400 * DAY_MS, forkSourceId: 'gone-parent' },
  });
  h.failures.push(() => {
    h.live.child!.lastOpenedAt = 21;
    return Object.assign(new Error('other window saved opened time'), { code: 'SETTINGS_CONFLICT' });
  });
  const source = { childId: 'child', sourceId: 'parent' };
  assert.deepEqual(await Promise.all([
    h.store.writeSessionForkSource(source),
    h.store.writeSessionOpened('child', 9),
    h.store.writeSessionSeen('child', 3),
    h.store.pruneSessionList({
      presentSessionIds: new Set(['child', 'peer']),
      pinnedSessionIds: new Set(),
      now: CLEANUP_NOW,
    }),
  ]), [true, true, true, ['stale']]);
  assert.deepEqual(h.live, {
    child: { forkSourceId: 'parent', lastOpenedAt: 21, lastSeenSeq: 3 },
    peer: { lastSeenSeq: 7 },
  });
  const initialCalls = h.calls.length;
  assert.equal(await h.store.writeSessionForkSource(source), true);
  assert.equal(await h.store.writeSessionForkSource({ ...source, sourceId: 'different' }), false);
  assert.equal(await h.store.writeSessionForkSource({ ...source, sourceId: 'child' }), false);
  assert.equal(await h.store.writeSessionForkSource({ ...source, sourceId: ' ' }), false);
  assert.equal(h.calls.length, initialCalls, 'idempotent and contradictory writes stay local');
  assert.deepEqual(h.calls.map(({ revision }) => revision), [7, 8, 9, 10]);
});

test('initializing unread cursors batches rows and preserves a concurrent higher cursor', async () => {
  const h = settingsHarness({ a: { lastSeenSeq: 1 }, b: {} });
  h.failures.push(() => {
    h.live.a!.lastSeenSeq = 9;
    return Object.assign(new Error('concurrent read'), { code: 'SETTINGS_CONFLICT' });
  });
  assert.equal(await h.store.writeSessionSeenBatch(new Map([['a', 4], ['b', 3]])), true);
  assert.deepEqual(h.calls.map(call => call.ops.map(op => op.path[1])), [['a', 'b'], ['b']]);
  assert.deepEqual(h.live, { a: { lastSeenSeq: 9 }, b: { lastSeenSeq: 3 } });
});

test('revision conflict rereads and retries once; permanent failure logs and never rejects the caller', async () => {
  const h = settingsHarness();
  const conflict = Object.assign(new Error('concurrent edit'), { code: 'SETTINGS_CONFLICT' });
  h.failures.push(conflict);
  assert.equal(await h.layer.writeSessionOpened('a', 100), true);
  assert.deepEqual(h.calls.map((c) => c.revision), [7, 8]);
  assert.equal(h.reads, 2, 'each retry rereads the live preferences');
  h.failures.push(conflict, conflict);
  assert.equal(await h.layer.writeSessionSeen('a', 3), false);
  assert.equal(h.calls.length, 4, 'second conflict is not retried indefinitely');
  assert.equal(h.live.a!.lastSeenSeq, undefined);
  assert.match(h.warnings.join('\n'), /lastSeenSeq write failed/);
});

test('revision 不可得（条目不可描述）时绝不降级为无守卫写：sessionList 写入全部 fail-open', async () => {
  const h = settingsHarness({ stale: { lastOpenedAt: CLEANUP_NOW - 400 * DAY_MS } });
  h.hideDescriptor();
  assert.deepEqual(await h.store.pruneSessionList({
    presentSessionIds: new Set(),
    pinnedSessionIds: new Set(),
    now: CLEANUP_NOW,
  }), [], '删除是不可逆动作：没有 revision 守卫就整轮放弃');
  assert.equal(await h.store.writeSessionOpened('fresh', 5), false);
  assert.equal(await h.store.writeSessionSeen('fresh', 1), false);
  assert.equal(await h.store.writeSessionForkSource({ childId: 'fresh', sourceId: 'parent' }), false);
  assert.deepEqual(h.calls, [], 'describe 缺条目不等于可以发无 expectedRevision 的 mutate');
  assert.deepEqual(Object.keys(h.live), ['stale'], '无守卫路径不得落盘');
  assert.match(h.warnings.join('\n'), /not describable|prune failed|write failed/);

  h.showDescriptor();
  assert.equal(await h.store.writeSessionOpened('fresh', 5), true, '恢复可描述后正常带 revision 写入');
  assert.deepEqual((h.calls as { revision?: number }[]).map((call) => call.revision), [7]);
});

test('read failure or missing seam means zero writes; queued writes do not regress opened/seen cursors', async () => {
  const h = settingsHarness();
  h.failReads();
  assert.equal(h.store.readSessionList(), undefined);
  assert.equal(await h.store.writeSessionOpened('a', 9), false);
  assert.equal(await h.store.writeSessionSeen('a', 0), false);
  assert.equal(await h.store.writeSessionForkSource({ childId: 'a', sourceId: 'parent' }), false);
  assert.deepEqual(h.calls, []);
  const absent = new ConfigStore(new UserSettingsLayer(h.ctx, { batchDelayMs: 1 } as PluginConfig), () => undefined);
  assert.equal(absent.readSessionList(), undefined);
  assert.equal(await absent.writeSessionSeen('a', 0), false);
  const live = settingsHarness();
  await Promise.all([live.store.writeSessionOpened('a', 20), live.store.writeSessionOpened('a', 10)]);
  await live.store.writeSessionSeen('a', 4);
  await live.store.writeSessionSeen('a', 2);
  assert.deepEqual(live.live, { a: { lastOpenedAt: 20, lastSeenSeq: 4 } });
  assert.equal(live.calls.length, 2);
  assert.equal(await live.store.writeSessionSeen('', 2), false);
  assert.equal(await live.store.writeSessionSeen('a', -2), false);
  assert.equal(await live.store.writeSessionOpened('a', NaN), false);
});

test('seen 游标单调：已立的游标不被更小的写拨回，第二次写零 mutate（writeSessionListField 单调守卫，L16 GAP-2）', async () => {
  const h = settingsHarness();
  assert.equal(await h.store.writeSessionSeen('a', 9), true);
  assert.equal(h.calls.length, 1);
  assert.equal(
    await h.store.writeSessionSeen('a', 3),
    true,
    '迟到的更小写如实返回成功（幂等语义），但不发生宿主写入',
  );
  assert.equal(h.calls.length, 1, '第二次写零 mutate 调用（单调守卫拦下）');
  assert.equal(h.store.readSessionListEntry('a')?.lastSeenSeq, 9, '读回仍是 9');
});

const completedTurn = [
  { type: 'user/message', seq: 0, time: 1, surfaceOp: 'append', data: { id: 'u1', role: 'user', content: [{ type: 'text', text: 'question' }], source: { kind: 'user' } } },
  { type: 'turn/start', seq: 1, time: 2, data: { turn: 1 } },
  { type: 'turn/end', seq: 2, time: 3, data: { turn: 1, reason: { kind: 'completed' } } },
];

function runtimeHarness() {
  const prefs = settingsHarness();
  const pushed: PresentationEvent[] = [];
  const sessionsById = new Map<string, ReturnType<typeof session>>();
  const lifecycle: string[] = [];
  const controls: {
    duringFork?: () => void;
    afterWrite?: (id: string) => void;
    duringHandoff?: () => void;
    workspace?: { resolveBySession(id: string): unknown };
    noQuery?: boolean;
    blank?: boolean;
  } = {};
  function session(id: string, events = completedTurn) {
    return {
      id, header: { id, version: 4, createdAt: 1, isSeeded: false, cwd: process.cwd() },
      seq: events.length, inheritedEventCount: 0, surface: { nodes: [] },
      snapshotEvents: () => events,
      readEvents: async () => events,
      readonlyView() { return {
        header: this.header, seq: this.seq, snapshotEvents: this.snapshotEvents,
        inheritedEventCount: 0,
        fork: async (childId: string, options: { at: number; meta: object }) => {
          lifecycle.push('fork');
          assert.equal(options.at, 2);
          assert.deepEqual(options.meta, {});
          if (failures.persist) throw new Error('child persistence failed');
          const child = session(childId, events.slice(0, options.at + 1));
          child.header.isSeeded = true;
          sessionsById.set(childId, child);
          controls.afterWrite?.(childId);
          controls.duringFork?.();
          return { header: child.header, close: async () => { lifecycle.push('close'); } };
        },
      }; },
      requestHeader: () => undefined,
      append: () => {},
    };
  }
  function handle(id: string): AgentHandle {
    const ownedSession = sessionsById.get(id) ?? session(id);
    sessionsById.set(id, ownedSession);
    return { agent: {
      model: testAgentModel(),
      id, status: 'idle', session: ownedSession, inbox: { nextTurn: [], nextStep: [] },
      ctx: { get: () => undefined, on: () => () => false },
      followup: () => {}, inject: () => {}, steer: () => {},
      cancel: () => {}, whenIdle: async () => {},
    }, dispose: async () => {
      lifecycle.push(id === 'source' ? 'release-source' : 'dispose-child');
    } } as unknown as AgentHandle;
  }
  const source = handle('source');
  const failures = { resume: false, replay: false, startup: false, flush: false, persist: false, handoff: false, create: false };
  const native = {
    startTui: () => { if (failures.startup) throw new Error('startTui failed'); },
    pushEvents: (batch: PresentationEvent[]) => {
      if (failures.replay && batch.some((e) => e.kind === 'session_reset' && (e.payload as {sessionId?: string}).sessionId !== 'source')) {
        throw new Error('target replay failed');
      }
      pushed.push(...batch);
    }, dispose: () => {},
  } as NativeBinding;
  const sessions = {
    list: () => [], get: (id: string) => sessionsById.get(id),
    flush: async () => { if (failures.flush) throw new Error('source flush failed'); },
  };
  const ctx = {
    settings: prefs.settings,
    on: () => () => false,
    get: (name: string) => {
      if (name === 'sessions') return sessions;
      if (name === 'remoteAccess') return { decide: () => ({ kind: 'allow' }) };
      if (name === 'sessionPersistence') {
        const rows = [{ header: session('target').header, revision: 'r' }, { header: session('draft', []).header, revision: 'r' }];
        return { list: async () => rows, stat: async (id: string) => controls.afterWrite && sessionsById.has(id)
          ? { header: sessionsById.get(id)!.header, revision: 'r', sizeBytes: 90 }
          : rows.find(row => row.header.id === id) };
      }
      if (name === 'workspaceRegistry') return controls.workspace ?? { archivedSessionIds: [], resolveBySession: () => undefined };
      if (name === 'sessionProjections') return pickerProjections;
      if (name === 'sessionQuery') return controls.noQuery ? undefined : {
        getListMetadata: (s: { id: string }) => ({ blank: controls.blank ?? s.id === 'draft' }),
        observeSession: async (id: string) => pickerObservation([], id === 'draft'),
      };
      if (name === 'sessionData') return { open: () => assert.fail('no second write lease') };
      if (name === 'agents') return {
        turnBoundaryOf: () => ({ openTurnStartSeq: null, lastTurn: 0, lastStepBoundary: null }),
        createFromData: async (data: { header: { id: string }; close(): Promise<void> }, options: object) => {
          lifecycle.push('handoff');
          controls.duringHandoff?.();
          assert.ok(!('mode' in options));
          if (failures.handoff) {
            await data.close();
            throw new Error('child setup failed');
          }
          const agent = handle(data.header.id);
          const dispose = agent.dispose;
          agent.dispose = async () => { await dispose(); await data.close(); };
          return agent;
        },
        resume: async ({ resumeSessionId, setup }: Parameters<AgentRegistry['resume']>[0]) => {
          lifecycle.push('resume-' + resumeSessionId);
          if (failures.resume && String(resumeSessionId) !== 'source') throw new Error('target resume failed');
          if (resumeSessionId === 'draft') {
            sessionsById.set(resumeSessionId, session(resumeSessionId, []));
            const draft = handle(resumeSessionId);
            Object.assign(draft.agent, { id: resumeSessionId });
            const prepared = await setup!(draft.agent.ctx, draft.agent);
            prepared?.commit();
            return draft;
          }
          return handle(String(resumeSessionId));
        },
        create: async () => {
          if (failures.create) throw new Error('target create failed');
          return handle('created');
        },
      };
      return undefined;
    },
  } as unknown as Context;
  const state = {
    disposed: false, inputStopped: false, restartBusy: false, tuiReady: true,
    // The fake TUI never owns the terminal. Keep the test reporter connected.
    consoleCapture: { buffered: () => 0, pendingChars: () => 0, release: () => {} },
    sessions, session: source.agent.session, handle: source, native,
    batcher: null, configStore: prefs.store,
    modelSelectionRef: { current: { provider: 'p', model: 'm' }, assembled: undefined },
    lastSeq: 2, durableTurnLoadWatermark: 0, deliveredWindow: null,
    transitionCoordinator: new AgentTransitionCoordinator(),
    inputLockRequestId: null,
  } as unknown as RuntimeState;
  adoptLegacyWindow(state);
  state.callbacks = composeRuntimeCallbacks(ctx, prefs.config, state, prefs.logger);
  return { prefs, ctx, state, failures, pushed, handle, lifecycle, controls, cleanup: () => disposeChatBindings(state) };
}

test('resume commit records only the actual target after successful replay and exposes a committed receipt', async () => {
  const h = runtimeHarness();
  try {
    const receipt = await switchIntoSession(h.ctx, h.prefs.config, h.state, h.prefs.logger, 'target');
    await settle();
    assert.deepEqual(receipt, { status: 'committed', targetSessionId: 'target', generation: 1, entry: 'resume' });
    // （水位）：成功 replay 投递还会为 target 写 lastSeenSeq —— 本测的
    // 合同是「opened 只记实际 target」，故过滤到 lastOpenedAt 后断言。
    const openedCalls = h.prefs.calls.filter((c) => c.ops[0]!.path[2] === 'lastOpenedAt');
    assert.equal(openedCalls.length, 1);
    assert.equal(openedCalls[0]!.ops[0]!.path[1], 'target');
    assert.ok(h.prefs.live.target!.lastOpenedAt! > 0);
    assert.equal(h.prefs.live.source, undefined);
  } finally { h.cleanup(); }
});

test('fork 冻结窗口内的 session/event 继续折 provenance，且不做 restore 全量重种', async () => {
  const h = runtimeHarness();
  // enterChat 通过 ctx.on 注册 listener；本测把它换成可手动投递的总线。
  const listeners = new Map<string, Set<(...args: unknown[]) => void>>();
  (h.ctx as unknown as {
    on: (name: string, listener: (...args: unknown[]) => void) => () => boolean;
  }).on = (name, listener) => {
    const set = listeners.get(name) ?? new Set();
    set.add(listener);
    listeners.set(name, set);
    return () => {
      set.delete(listener);
      return set.size === 0;
    };
  };
  const fire = (name: string, ...args: unknown[]): void => {
    for (const listener of [...(listeners.get(name) ?? [])]) listener(...args);
  };
  const seeds: Array<{ id: string; length: number }> = [];
  const events: Array<{ id: string; seq: number }> = [];
  const idOf = (session: unknown): string => String((session as { id?: unknown; header?: { id?: unknown } }).id
    ?? (session as { header?: { id?: unknown } }).header?.id ?? '');
  const originalSeed = RuntimeSnapshotBuilder.prototype.seedUsageCacheProvenance;
  const originalOnEvent = RuntimeSnapshotBuilder.prototype.onEvent;
  let injected = false;
  RuntimeSnapshotBuilder.prototype.seedUsageCacheProvenance = function (
    this: RuntimeSnapshotBuilder,
    session: SessionLike,
    eventsToSeed: readonly SessionEventLike[],
  ): void {
    originalSeed.call(this, session, eventsToSeed);
    const id = idOf(session);
    seeds.push({ id, length: eventsToSeed.length });
    if (id === 'source' || injected) return;
    injected = true;
    queueMicrotask(() => {
      const childEvents = session.snapshotEvents() as Array<{ seq: number; type: string; time: number; data?: unknown }>;
      const seq = childEvents.length;
      childEvents.push({
        seq,
        type: 'assistant/message',
        time: 4,
        data: { turn: 0, step: 0, stream: [], usage: { inputTokens: 20, outputTokens: 5 } },
      });
      (session as unknown as { seq: number }).seq = seq + 1;
      fire('session/event', session, childEvents.at(-1));
    });
  };
  RuntimeSnapshotBuilder.prototype.onEvent = function (
    this: RuntimeSnapshotBuilder,
    event: SessionEventLike,
    session?: SessionLike | null,
  ): Promise<void> {
    // The frozen-window event must still reach the snapshot lane (provenance is
    // folded here); input freeze only owns user input, not durable accounting.
    events.push({ id: idOf(session), seq: event.seq ?? -1 });
    return originalOnEvent.call(this, event, session);
  };

  try {
    const receipt = await transitionToFork(h.ctx, h.prefs.config, h.state, h.prefs.logger, 2);
    await settle();
    assert.equal(receipt?.status, 'committed');
    const childId = receipt!.targetSessionId;
    assert.equal(seeds.filter((seed) => seed.id === childId).length, 1, 'child 只有 enterChat 一次种子，无 restore 重种');
    assert.ok(
      events.some((entry) => entry.id === childId && entry.seq === 3),
      '冻结窗口内投递的 fork 子会话事件仍进入快照 lane 折入 provenance',
    );
  } finally {
    RuntimeSnapshotBuilder.prototype.seedUsageCacheProvenance = originalSeed;
    RuntimeSnapshotBuilder.prototype.onEvent = originalOnEvent;
    h.cleanup();
  }
});

test('new creates and records the new id; empty draft new is neutral with zero writes', async () => {
  const h = runtimeHarness();
  try {
    await newSessionFromCommand(h.ctx, h.prefs.config, h.state, h.prefs.logger);
    await settle();
    assert.deepEqual(Object.keys(h.prefs.live), ['created']);
  } finally { h.cleanup(); }
  const empty = runtimeHarness();
  try {
    empty.controls.blank = true;
    empty.state.session!.snapshotEvents = () => [];
    await newSessionFromCommand(empty.ctx, empty.prefs.config, empty.state, empty.prefs.logger);
    await settle();
    assert.deepEqual(empty.prefs.calls, []);
  } finally { empty.cleanup(); }
});

test('ordinary startup new and claim write only after accepted first-screen entry; config resume path does not', async () => {
  for (const mode of ['new', 'claim'] as const) {
    const h = runtimeHarness();
    try {
      const chosen = await claimOrCreateAgent(h.ctx, h.prefs.config, h.state, h.prefs.logger, process.cwd(), mode);
      assert.equal(await enterStartupSession(h.ctx, h.prefs.config, h.state, h.prefs.logger, chosen), true);
      await settle();
      assert.deepEqual(Object.keys(h.prefs.live), [mode === 'claim' ? 'draft' : 'created']);
    } finally { h.cleanup(); }
  }
  const explicit = runtimeHarness();
  try {
    await enterChat(explicit.ctx, explicit.prefs.config, explicit.state, explicit.prefs.logger, explicit.handle('explicit-config'), false);
    await settle();
    assert.deepEqual(
      explicit.prefs.calls.filter((c) => c.ops[0]!.path[2] === 'lastOpenedAt'),
      [],
      'plain entry used by config.resumeSessionId is intentionally not hooked (opened; S5 first-screen watermark is a delivery-chain write, not an opened write)',
    );
  } finally { explicit.cleanup(); }
});

test('fork and rewind record the child and its direct source without altering chat_start', async () => {
  for (const entry of ['fork', 'rewind'] as const) {
    const h = runtimeHarness();
    try {
      const source = h.state.session!;
      const history = source.snapshotEvents();
      Object.assign(source, { seq: 4 });
      source.snapshotEvents = () => [...history, {
        type: 'session/title', seq: SessionSeq(3), time: 4,
        data: { title: 'Original', messageSeqs: [], source: { kind: 'user' } },
      }];
      const receipt = await transitionToFork(h.ctx, h.prefs.config, h.state, h.prefs.logger, 2, { entry });
      await settle();
      assert.equal(receipt?.status, 'committed');
      assert.equal(receipt?.entry, entry);
      assert.notEqual(receipt?.targetSessionId, 'source');
      assert.deepEqual(Object.keys(h.prefs.live), [receipt!.targetSessionId]);
      assert.equal(h.prefs.live[receipt!.targetSessionId]?.forkSourceId, 'source');
      const start = h.pushed.find((event) => event.kind === 'chat_start' && event.sessionId === receipt?.targetSessionId);
      assert.ok(start);
      const payload = start.payload as Record<string, unknown>;
      assert.equal(payload.parentSession, undefined);
      assert.deepEqual(payload.branchSource, { id: 'source', title: 'Original' });
    } finally { h.cleanup(); }
  }
});

test('a late fork rollback retains the persisted edge, while preference failure cannot undo the fork', async () => {
  const rolled = runtimeHarness();
  try {
    rolled.failures.handoff = true;
    assert.equal(await transitionToFork(rolled.ctx, rolled.prefs.config, rolled.state, rolled.prefs.logger, 2), undefined);
    await settle();
    const edges = Object.entries(rolled.prefs.live).filter(([, entry]) => entry.forkSourceId);
    assert.equal(edges.length, 1);
    const edge = edges[0];
    assert.ok(edge);
    const [childId, entry] = edge;
    assert.notEqual(childId, 'source');
    assert.equal(entry.forkSourceId, 'source');
    assert.equal(entry.lastOpenedAt, undefined);
    assert.equal(windowOf(rolled.state)?.sessionId, 'source');
  } finally { rolled.cleanup(); }

  const noSettings = runtimeHarness();
  try {
    noSettings.prefs.hideDescriptor();
    const result = await transitionToFork(noSettings.ctx, noSettings.prefs.config, noSettings.state, noSettings.prefs.logger, 2);
    await settle();
    assert.equal(result?.status, 'committed');
    assert.equal(windowOf(noSettings.state)?.sessionId, result?.targetSessionId);
    assert.deepEqual(noSettings.prefs.live, {});
    assert.match(noSettings.prefs.warnings.join('\n'), /Fork source preference unavailable/);
  } finally { noSettings.cleanup(); }
});

test('rejected, failed, rolled-back and failed startup entrances perform zero opened mutations', async () => {
  for (const failure of ['self', 'missing', 'resume', 'replay', 'flush', 'create'] as const) {
    const h = runtimeHarness();
    try {
      if (['resume', 'replay', 'flush', 'create'].includes(failure)) h.failures[failure as 'resume'|'replay'|'flush'|'create'] = true;
      const target = failure === 'self' ? 'source' : failure === 'missing' ? 'missing' : failure === 'create' ? undefined : 'target';
      const receipt = await switchIntoSession(h.ctx, h.prefs.config, h.state, h.prefs.logger, target);
      await settle();
      assert.equal(receipt, undefined, failure);
      // （水位）：失败切换不发生投递、回滚落回 source 的成功 replay 也只写
      // lastSeenSeq —— 本测合同是「零 opened 写入」，过滤后断言。
      assert.deepEqual(h.prefs.calls.filter((c) => c.ops[0]!.path[2] === 'lastOpenedAt'), [], failure);
    } finally { h.cleanup(); }
  }
  for (const failure of ['persist', 'handoff', 'replay'] as const) {
    const h = runtimeHarness();
    try {
      h.failures[failure] = true;
      assert.equal(await transitionToFork(h.ctx, h.prefs.config, h.state, h.prefs.logger, 2), undefined);
      await settle();
      assert.deepEqual(h.prefs.calls.filter((c) => c.ops[0]!.path[2] === 'lastOpenedAt'), [], `fork ${failure}`);
      if (failure === 'persist') {
        assert.equal(h.prefs.calls.some(({ ops }) => ops.some((op) => op.path[2] === 'forkSourceId')), false);
      }
    } finally { h.cleanup(); }
  }
  const startup = runtimeHarness();
  try {
    startup.failures.startup = true;
    assert.equal(await enterStartupSession(startup.ctx, startup.prefs.config, startup.state, startup.prefs.logger, startup.handle('startup-fail')), false);
    await settle();
    assert.deepEqual(startup.prefs.calls.filter((c) => c.ops[0]!.path[2] === 'lastOpenedAt'), []);
  } finally { startup.cleanup(); }
});

test('resume_complete after a refused action is not an opened receipt; stale committed receipt is ignored', async () => {
  const h = runtimeHarness();
  try {
    handleAction(h.ctx, h.prefs.config, h.state, h.prefs.logger, { type: 'resume-apply', requestId: 'resume-1' });
    await settle();
    assert.ok(h.pushed.some((e) => e.kind === 'resume_complete'));
    assert.deepEqual(h.prefs.calls, []);
    recordSessionOpened(h.state, h.prefs.logger, { status: 'committed', targetSessionId: 'source', generation: 99, entry: 'resume' });
    recordSessionOpened(h.state, h.prefs.logger, { status: 'committed', targetSessionId: 'other', generation: 0, entry: 'new' });
    await settle();
    assert.deepEqual(h.prefs.calls, []);
  } finally { h.cleanup(); }
});

test('preferences failure does not turn a successful committed switch into a failed user action', async () => {
  const h = runtimeHarness();
  try {
    // （水位）：同一 committed 切换先入队 lastSeenSeq 写（投递链），再入队
    // opened 写 —— 两个偏好写各消费一个注入失败，断言不变：偏好失败不得
    // 反噬切换本身。
    h.prefs.failures.push(new Error('profile is unwritable'), new Error('profile is unwritable'));
    const receipt = await switchIntoSession(h.ctx, h.prefs.config, h.state, h.prefs.logger, 'target');
    await settle();
    assert.equal(receipt?.status, 'committed');
    assert.equal(h.state.session!.id, 'target');
    assert.equal(h.state.inputStopped, false);
    assert.equal(h.prefs.live.target, undefined);
    assert.match(h.prefs.warnings.join('\n'), /profile is unwritable/);
  } finally { h.cleanup(); }
});

// ---------------------------------------------------------------------------
// 清理只在完整同步后由调用方触发，这里验写面本身。
// ---------------------------------------------------------------------------

const DAY_MS = 24 * 60 * 60 * 1000;
const CLEANUP_NOW = Date.UTC(2026, 9, 31, 12, 0, 0);

test('F-D8 prune unsets whole stale entries with mutate, preserving present/pinned-window/archived/never-opened rows', async () => {
  const h = settingsHarness({
    stale: { lastOpenedAt: CLEANUP_NOW - 31 * DAY_MS },
    fresh: { lastOpenedAt: CLEANUP_NOW - 29 * DAY_MS },
    exact: { lastOpenedAt: CLEANUP_NOW - 30 * DAY_MS },
    present: { lastOpenedAt: CLEANUP_NOW - 400 * DAY_MS },
    pinnedStale: { lastOpenedAt: CLEANUP_NOW - 90 * DAY_MS },
    pinnedFresh: { lastOpenedAt: CLEANUP_NOW - 89 * DAY_MS },
    archived: { lastOpenedAt: CLEANUP_NOW - 400 * DAY_MS },
    neverOpened: { lastSeenSeq: 4 },
  });
  const removed = await h.store.pruneSessionList({
    presentSessionIds: new Set(['present']),
    pinnedSessionIds: new Set(['pinnedStale', 'pinnedFresh']),
    archivedSessionIds: new Set(['archived']),
    now: CLEANUP_NOW,
  });
  assert.deepEqual(removed, ['stale', 'exact', 'pinnedStale'], '只删证明缺席超窗口的条目');
  assert.deepEqual(h.calls, [{
    ns: 'dsh-build',
    ops: [
      { op: 'unset', path: ['sessionList', 'stale'] },
      { op: 'unset', path: ['sessionList', 'exact'] },
      { op: 'unset', path: ['sessionList', 'pinnedStale'] },
    ],
    revision: 7,
  }], '一次 mutate 提交整批 unset，绝不使用 update 的深合并');
  assert.deepEqual(Object.keys(h.live).sort(), ['archived', 'fresh', 'neverOpened', 'pinnedFresh', 'present']);
});

test('F-D8 prune is a no-op without candidates (zero writes) and on a failed read (never delete on missing evidence)', async () => {
  const clean = settingsHarness({ present: { lastOpenedAt: 1 } });
  assert.deepEqual(await clean.store.pruneSessionList({
    presentSessionIds: new Set(['present']),
    pinnedSessionIds: new Set(),
    now: CLEANUP_NOW,
  }), []);
  assert.deepEqual(clean.calls, [], '没有可删条目就不发 mutate');

  const broken = settingsHarness({ stale: { lastOpenedAt: 1 } });
  broken.failReads();
  assert.deepEqual(await broken.store.pruneSessionList({
    presentSessionIds: new Set(),
    pinnedSessionIds: new Set(),
    now: CLEANUP_NOW,
  }), []);
  assert.deepEqual(broken.calls, [], '读失败 ≠ 空库：不得写出任何删除');
});

test('F-D8 prune retries one revision conflict after rereading, and fails open on a second one', async () => {
  const h = settingsHarness({ stale: { lastOpenedAt: CLEANUP_NOW - 400 * DAY_MS } });
  const conflict = Object.assign(new Error('concurrent edit'), { code: 'SETTINGS_CONFLICT' });
  h.failures.push(conflict);
  const removed = await h.store.pruneSessionList({
    presentSessionIds: new Set(),
    pinnedSessionIds: new Set(),
    now: CLEANUP_NOW,
  });
  assert.deepEqual(removed, ['stale']);
  assert.deepEqual(h.calls.map((c) => c.revision), [7, 8], '冲突后重读 revision 再提交一次');
  assert.deepEqual(Object.keys(h.live), [], '重试成功后条目确实被删');

  const stuck = settingsHarness({ stale: { lastOpenedAt: CLEANUP_NOW - 400 * DAY_MS } });
  stuck.failures.push(conflict, conflict);
  assert.deepEqual(await stuck.store.pruneSessionList({
    presentSessionIds: new Set(),
    pinnedSessionIds: new Set(),
    now: CLEANUP_NOW,
  }), []);
  assert.deepEqual(Object.keys(stuck.live), ['stale'], '第二次冲突不再重试，条目保留');
  assert.match(stuck.warnings.join('\n'), /sessionList prune failed/);
});

test('F-D8 prune queues behind opened/seen writes on the same serial tail', async () => {
  const h = settingsHarness({ stale: { lastOpenedAt: CLEANUP_NOW - 400 * DAY_MS } });
  const opened = h.store.writeSessionOpened('opening', 5);
  const pruned = h.store.pruneSessionList({
    presentSessionIds: new Set(['opening']),
    pinnedSessionIds: new Set(),
    now: CLEANUP_NOW,
  });
  await Promise.all([opened, pruned]);
  assert.deepEqual(h.calls.map((c) => c.ops[0]!.op), ['set', 'unset'], '先排队先落盘');
  assert.deepEqual(Object.keys(h.live).sort(), ['opening']);
});

for (const entry of ['fork', 'rewind'] as const) {
  test(entry + ' preserves an unbound parent without a query, hands off once and restores input', async () => {
    const h = runtimeHarness();
    try {
      h.controls.noQuery = true;
      const original = windowOf(h.state);
      const result = await transitionToFork(h.ctx, h.prefs.config, h.state, h.prefs.logger, 2, { entry });
      assert.equal(result?.status, 'committed');
      assert.equal(h.state.liveSessions?.get('source'), original);
      assert.deepEqual(h.lifecycle, ['fork', 'handoff']);
      assert.equal(h.state.inputStopped, false);
      assert.equal(h.state.inputLockRequestId, null);
      assert.equal(h.pushed.filter(e => e.kind === 'input_lock').length, 1);
      assert.equal(h.pushed.filter(e => e.kind === 'input_unlock').length, 1);
    } finally { h.cleanup(); }
  });
}

test('a legacy child can fork without an optional ancestor query', async () => {
  const h = runtimeHarness();
  try {
    const parent = h.handle('source').agent.session;
    Object.assign(parent.header, { origin: 'rewind', parentSession: 'ancestor' });
    h.controls.noQuery = true;
    h.controls.workspace = { resolveBySession: () => undefined };
    const result = await transitionToFork(h.ctx, h.prefs.config, h.state, h.prefs.logger, 2);
    assert.equal(result?.status, 'committed');
    assert.deepEqual(h.lifecycle, ['fork', 'handoff']);
  } finally { h.cleanup(); }
});

for (const phase of ['duringFork', 'duringHandoff', 'handoff', 'attach', 'replay'] as const) {
  test('ordinary fork retains the parent and closes only the failed child on ' + phase, async () => {
    const h = runtimeHarness();
    try {
      if (phase === 'duringFork' || phase === 'duringHandoff') {
        const { instance } = windowOf(h.state)!;
        h.controls[phase] = () => { h.state.deliveredWindow = { sessionId: 'source', instance, generation: 12 }; };
      } else if (phase === 'attach') {
        h.controls.workspace = { resolveBySession: id => id !== 'source' ? undefined : ({ id: 'main', sessionIds: ['source'], attachSession: async () => {
          h.lifecycle.push('attach');
          throw new Error('workspace refused');
        } }) };
      } else h.failures[phase] = true;
      const result = await transitionToFork(h.ctx, h.prefs.config, h.state, h.prefs.logger, 2, { entry: 'rewind' });
      assert.equal(result, undefined);
      assert.equal(windowOf(h.state)?.sessionId, 'source');
      assert.equal(h.state.inputStopped, false);
      assert.equal(h.state.inputLockRequestId, null);
      assert.deepEqual(h.lifecycle, {
        duringFork: ['fork', 'close'],
        duringHandoff: ['fork', 'handoff', 'dispose-child', 'close'],
        handoff: ['fork', 'handoff', 'close'],
        attach: ['fork', 'handoff', 'attach', 'dispose-child', 'close'],
        replay: ['fork', 'handoff', 'dispose-child', 'close'],
      }[phase]);
      const rejection = h.pushed.find(e => e.kind === 'command_result' && (e.payload as { outcome: string }).outcome === 'error');
      assert.match(JSON.stringify(rejection?.payload), /session-[a-f0-9-]{36}/);
      assert.match(JSON.stringify(rejection?.payload), /未登记到工作区|No workspace registration/i);
    } finally { h.cleanup(); }
  });
}


test('timeline admission requires the original window, its scope and a finalized answer', async () => {
  const h = runtimeHarness();
  try {
    const entry = windowOf(h.state)!;
    const stamp = { sessionId: entry.sessionId, instance: entry.instance, generation: 1 };
    h.state.deliveredWindow = stamp;
    const origin = { ...stamp, pane: 'main' as const };
    const action = { type: 'fork-apply', scope: 'timeline', sessionId: entry.sessionId,
      generation: 1, projectionRevision: 2, boundary: 2, origin } as const;
    for (const patch of [
      { sessionId: 'other' }, { generation: 2 }, { origin: { ...origin, pane: 'side' } },
      { origin: { ...origin, generation: 0 } }, { origin: { ...origin, instance: 'expired' } },
      { origin: undefined }, { scope: undefined }, { projectionRevision: 1 }, { projectionRevision: 3 },
      { boundary: 1 }, { boundary: undefined },
    ]) {
      h.state.callbacks!.onAction({ ...action, ...patch } as TuiAction);
    }
    assert.ok(!h.pushed.some(e => e.kind === 'input_lock'));
    h.state.callbacks!.onAction(action);
    await h.state.transitionCoordinator.whenIdle();
    await settle();
    assert.equal(h.pushed.filter(e => e.kind === 'input_lock').length, 1);
    assert.equal(h.pushed.filter(e => e.kind === 'input_unlock').length, 1);
    assert.deepEqual(h.lifecycle, []);
    assert.equal(windowOf(h.state), entry);
    assert.equal(h.state.inputStopped, false);
  } finally { h.cleanup(); }
});

for (const failure of ['write', 'registered', 'unknown'] as const) {
  test(`fork reports the saved ID and fresh workspace status on ${failure} failure`, async () => {
    const h = runtimeHarness();
    let child = '';
    const record = {
      id: 'ws-unique', sessionIds: ['source'],
      async attachSession(id: string) {
        child = id;
        if (failure === 'registered') record.sessionIds.push(id);
        throw new Error('response lost');
      },
    };
    h.controls.workspace = {
      resolveBySession(id) {
        if (failure === 'unknown' && child === id) throw new Error('unavailable');
        return record.sessionIds.includes(id) ? record : undefined;
      },
    };
    if (failure === 'write') h.controls.afterWrite = id => {
      child = id;
      throw new Error('write completed before error');
    };
    try {
      assert.equal(await transitionToFork(h.ctx, h.prefs.config, h.state, h.prefs.logger, 2), undefined);
      await settle();
      const notice = JSON.stringify(h.pushed.filter(e => e.kind === 'command_result').at(-1)?.payload);
      assert.ok(child && notice.includes(child), notice);
      assert.match(notice, failure === 'registered' ? /ws-unique/ : failure === 'unknown'
        ? /登记状态未知|registration unknown/i : /未登记到工作区|No workspace registration/i);
      assert.deepEqual(h.lifecycle, failure === 'write' ? ['fork'] : ['fork', 'handoff', 'dispose-child', 'close']);
      assert.equal(h.state.activeSessionId, 'source');
      assert.equal(h.prefs.live[child]?.forkSourceId, 'source');
    } finally { h.cleanup(); }
  });
}
