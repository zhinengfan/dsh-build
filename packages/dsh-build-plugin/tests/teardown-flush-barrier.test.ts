import { test } from 'node:test';
import assert from 'node:assert/strict';
import type { PresentationEvent } from '../src/types.js';
import { Context, type Logger } from '@deepseek-ai/cordis';
import type { Session, SessionStore } from '@deepseek-ai/dsh-session';
import { bindHostShutdown, confirmQuit, teardown } from '../src/runtime/teardown.js';
import { requestQuit } from '../src/pickers.js';
import { handleTerminalAction } from '../src/actions/surfaces.js';
import { liveTableOf, type RuntimeState } from '../src/runtime/state.js';
import { adoptLegacyWindow, bindTestWindow, windowOf } from './helpers/window.js';

const logger = { info() {}, warn() {}, debug() {}, error() {} } as unknown as Logger;

function sessionOf(id: string): Session {
  return { id, header: { id } } as unknown as Session;
}

function stateOf(overrides: Partial<RuntimeState> & { sessions?: SessionStore | null; session?: Session | null }): RuntimeState {
  const state = {
    disposed: false,
    inputStopped: false,
    resyncRequested: false,
    sessions: null,
    sessionPersistence: { flush: async () => {}, open: async () => ({ read: async () => ({ events: [] }), close: async () => {} }), stat: async () => ({ formatStatus: 'current' }) },
    session: null,
    handle: null,
    native: null,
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
    settingsScope: 'user',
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
    tuiReady: false,
    modelSelectionRef: { current: undefined, assembled: undefined },
    modelCatalogRevision: 0,
    disposeAdaptersWatch: null,
    permissionCatalogRevision: 0,
    disposePermissionCatalogWatch: null,
    lastSeq: -1,
    snapshotBuilder: null,
    disposeSnapshotTimer: null,
    workSurfaces: null,
    fileReferenceQuery: null,
    transitionCoordinator: {} as RuntimeState['transitionCoordinator'],
    deliveredWindow: null,
    durableTurnLoadWatermark: 0,
    ...overrides,
  } as RuntimeState;
  adoptLegacyWindow(state);
  return state;
}

async function quit(state: RuntimeState): Promise<number[]> {
  const codes: number[] = [];
  let resolveExit!: () => void;
  const exited = new Promise<void>((resolve) => { resolveExit = resolve; });
  const ctx = {
    get: (key: string) => key === 'appExit'
      ? (code?: number) => { codes.push(code ?? 0); resolveExit(); }
      : undefined,
  } as unknown as Context;
  requestQuit(ctx, state, logger);
  await Promise.race([exited, new Promise((_, reject) => setTimeout(() => reject(new Error('quit did not exit')), 2000))]);
  return codes;
}

test('Cordis keeps the window, agent loop and persistence alive through flush and read-back', async (t) => {
  const root = new Context();
  t.after(() => root.fiber.dispose());
  const order: string[] = [];
  const state = stateOf({
    sessions: {
      list: () => [sessionOf('current')],
      flush: async () => { order.push('flush'); return true; },
    } as unknown as SessionStore,
  });
  state.sessionPersistence!.stat = async () => {
    order.push('read-back');
    return { formatStatus: 'current' };
  };
  const host = await root.plugin(async (app) => {
    for (const key of ['agentLoop', 'sessionPersistence']) {
      await app.plugin(ctx => {
        ctx.provide(key, {});
        return () => { order.push(key); };
      });
    }
    await app.plugin(ctx => {
      ctx.effect(() => () => { order.push('window'); });
      return bindHostShutdown(ctx, state, logger, undefined);
    });
  });
  await host.dispose();
  assert.equal((await state.teardownRun)?.ok, true);
  assert.deepEqual(order.slice(0, 2), ['flush', 'read-back']);
  assert.deepEqual(order.slice(2).sort(), ['agentLoop', 'sessionPersistence', 'window']);
});

test('a missing or independently unloaded persistence service leaves the window running', async (t) => {
  const root = new Context();
  t.after(() => root.fiber.dispose());
  const state = stateOf({
    sessions: { list: () => [sessionOf('current')], flush: async () => true } as unknown as SessionStore,
    sessionPersistence: null,
  });
  const hangups = process.listenerCount('SIGHUP');
  const window = await root.plugin(ctx => bindHostShutdown(ctx, state, logger, undefined));
  assert.equal(process.listenerCount('SIGHUP'), hangups);
  const service = await root.plugin(ctx => { ctx.provide('sessionPersistence', {}); });
  await service.dispose();
  assert.equal(state.disposed, false);
  await window.dispose();
  const result = await state.teardownRun;
  assert.equal(result?.ok, false);
  assert.match(result.failures.join('\n'), /session persistence unavailable/);
});

test('a native terminal hangup requests host shutdown without starting a user quit', (t) => {
  const root = new Context();
  t.after(() => root.fiber.dispose());
  const codes: number[] = [];
  root.provide('appExit', (code: number) => { codes.push(code); });
  const state = stateOf({});
  handleTerminalAction(root, state, logger, { type: 'quit', reason: 'hangup' }, null);
  assert.deepEqual(codes, [0]);
  assert.equal(state.disposed, false);
});

test('hangups during quit cannot claim success before a failed flush', async (t) => {
  const root = new Context();
  t.after(() => root.fiber.dispose());
  const codes: number[] = [];
  const exit = (code: number) => { codes.push(code); };
  root.provide('appExit', exit);
  const state = stateOf({
    sessions: {
      list: () => [sessionOf('current')],
      flush: async () => { throw new Error('disk full'); },
    } as unknown as SessionStore,
  });
  const window = await root.plugin(ctx => bindHostShutdown(ctx, state, logger, exit));
  const hangup = process.listeners('SIGHUP').at(-1)!;
  requestQuit(root, state, logger);
  hangup('SIGHUP');
  handleTerminalAction(root, state, logger, { type: 'quit', reason: 'hangup' }, null);
  assert.deepEqual(codes, []);
  await state.teardownRun;
  assert.deepEqual(codes, [1]);
  await window.dispose();
  assert.ok(!process.listeners('SIGHUP').includes(hangup));
});

test('a native dispose failure cannot interrupt the process exit hooks', async (t) => {
  const root = new Context();
  t.after(() => root.fiber.dispose());
  const state = stateOf({
    native: { dispose() { throw new Error('native failure'); } } as unknown as RuntimeState['native'],
  });
  const window = await root.plugin(ctx => bindHostShutdown(ctx, state, logger, undefined));
  const onExit = process.listeners('exit').at(-1)!;
  assert.doesNotThrow(() => onExit(130));
  await window.dispose();
  assert.ok(!process.listeners('exit').includes(onExit));
});

test('a rejected public flush is not a clean quit: exit code 1', async () => {
  const current = sessionOf('s-current');
  const state = stateOf({
    sessions: {
      list: () => [current],
      flush: async () => { throw new Error('disk full'); },
    } as unknown as SessionStore,
  });
  assert.deepEqual(await quit(state), [1]);
  const result = await teardown(state, { kind: 'disposed' }, logger);
  assert.equal(result.ok, false);
  assert.match(result.failures.join('\n'), /flush failed for session s-current: disk full/);
});

test('flush returning false (no durability listener participated) exits 1', async () => {
  const state = stateOf({
    sessions: {
      list: () => [sessionOf('s1')],
      flush: async () => false,
    } as unknown as SessionStore,
  });
  assert.deepEqual(await quit(state), [1]);
  const result = await teardown(state, { kind: 'disposed' }, logger);
  assert.equal(result.ok, false);
  assert.match(result.failures.join('\n'), /no durability listener participated for session s1/);
});

test('legal empty teardown exits 0 without pretending a flush happened', async () => {
  const state = stateOf({ sessions: null, session: null });
  assert.deepEqual(await quit(state), [0]);
});

test('missing session coverage cannot exit 0 even when every known flush succeeds', async () => {
  const current = sessionOf('known');
  const state = stateOf({
    session: current,
    sessions: {
      // Enumeration is unavailable: sessions beyond the current window cannot
      // be ruled out, so coverage is unproven.
      flush: async () => true,
    } as unknown as SessionStore,
  });
  assert.deepEqual(await quit(state), [1]);
  const result = await teardown(state, { kind: 'disposed' }, logger);
  assert.equal(result.ok, false);
  assert.match(result.failures.join('\n'), /live-session coverage unproven/);
});

test('concurrent quit reuses one teardown run and cannot exit before the flush settles', async () => {
  let releaseFlush!: (value: boolean) => void;
  let flushCalls = 0;
  const flush = new Promise<boolean>((resolve) => { releaseFlush = resolve; });
  const state = stateOf({
    sessions: {
      list: () => [sessionOf('s1')],
      flush: async () => { flushCalls += 1; return flush; },
    } as unknown as SessionStore,
  });
  const first = teardown(state, { kind: 'user' }, logger);
  const second = teardown(state, { kind: 'user' }, logger);
  assert.equal(first, second, 'both quit paths must share the same completion');
  for (let tick = 0; tick < 100 && flushCalls === 0; tick += 1) {
    await new Promise<void>((resolve) => setImmediate(resolve));
  }
  assert.equal(flushCalls, 1, 'concurrent teardown must not flush twice');
  let settled = false;
  void first.then(() => { settled = true; });
  await new Promise((resolve) => setTimeout(resolve, 10));
  assert.equal(settled, false, 'teardown must not resolve while flush is in flight');
  releaseFlush(true);
  const [a, b] = await Promise.all([first, second]);
  assert.equal(a.ok, true);
  assert.equal(b.ok, true);
  assert.equal(flushCalls, 1);
});

test('current window, background table and store child sessions are all flushed', async () => {
  const current = sessionOf('current');
  const background = sessionOf('background');
  const child = sessionOf('child');
  const flushed: string[] = [];
  const state = stateOf({
    session: current,
    handle: { async dispose() {}, agent: { session: current, inbox: { nextStep: [], nextTurn: [] }, cancel() {}, whenIdle: async () => {} } } as unknown as RuntimeState['handle'],
    sessions: {
      list: () => [current, child],
      flush: async (session: Session) => { flushed.push(String(session.id)); return true; },
    } as unknown as SessionStore,
  });
  const hidden = bindTestWindow(state, {
    session: background,
    handle: { async dispose() {}, agent: { session: background, inbox: { nextStep: [], nextTurn: [] }, cancel() {}, whenIdle: async () => {} } },
  })!;
  state.activeSessionId = 'current';
  let drained = false;
  hidden.submitLane.whenIdle = async () => { drained = true; };
  assert.deepEqual(await quit(state), [0]);
  assert.equal(drained, true);
  assert.deepEqual(flushed.sort(), ['background', 'child', 'current']);
});

test('one failed flush does not hide the rest and still exits 1', async () => {
  const flushed: string[] = [];
  const state = stateOf({
    sessions: {
      list: () => [sessionOf('a'), sessionOf('b')],
      flush: async (session: Session) => {
        flushed.push(String(session.id));
        if (String(session.id) === 'a') throw new Error('write rejected');
        return true;
      },
    } as unknown as SessionStore,
  });
  assert.deepEqual(await quit(state), [1]);
  assert.deepEqual(flushed, ['a', 'b']);
});

test('a live handle without a session store is never a legal empty teardown', async () => {
  let cancelled = 0;
  const state = stateOf({
    sessions: null,
    session: null,
    handle: { async dispose() {}, agent: { cancel() { cancelled += 1; }, whenIdle: async () => {} } } as unknown as RuntimeState['handle'],
  });
  const result = await teardown(state, { kind: 'disposed' }, logger);
  assert.equal(result.ok, false);
  assert.equal(cancelled, 1, 'the live handle must still be cancelled');
  assert.match(result.failures.join('\n'), /coverage unproven|flush unavailable for session/);
  assert.deepEqual(await quit(stateOf({
    sessions: null,
    session: null,
    handle: { async dispose() {}, agent: { cancel() {}, whenIdle: async () => {} } } as unknown as RuntimeState['handle'],
  })), [1]);
});

test('a live handle session is included even when the window mirror is null', async () => {
  const handleSession = sessionOf('handle-session');
  const state = stateOf({
    sessions: null,
    session: null,
    handle: {
      async dispose() {},
      agent: { session: handleSession, cancel() {}, whenIdle: async () => {} },
    } as unknown as RuntimeState['handle'],
  });
  const result = await teardown(state, { kind: 'disposed' }, logger);
  assert.equal(result.ok, false);
  assert.match(result.failures.join('\n'), /coverage unproven|flush unavailable for session handle-session/);
});

test('a throwing top-level disposer is recorded but does not skip cancel/flush', async () => {
  let flushCalls = 0;
  const current = sessionOf('current');
  let cancelled = 0;
  const state = stateOf({
    session: current,
    handle: { async dispose() {}, agent: { cancel() { cancelled += 1; }, whenIdle: async () => {} } } as unknown as RuntimeState['handle'],
    sessions: {
      list: () => [current],
      flush: async () => { flushCalls += 1; return true; },
    } as unknown as SessionStore,
    disposeListener: () => { throw new Error('surface boom'); },
  });
  const result = await teardown(state, { kind: 'disposed' }, logger);
  assert.equal(result.ok, false);
  assert.equal(cancelled, 1);
  assert.equal(flushCalls, 1);
  assert.match(result.failures.join('\n'), /surface dispose \(current\) failed: surface boom/);
});

test('a throwing background surface is recorded but the other sessions still flush', async () => {
  const current = sessionOf('current');
  const background = sessionOf('background');
  const flushed: string[] = [];
  const state = stateOf({
    session: current,
    handle: { async dispose() {}, agent: { cancel() {}, whenIdle: async () => {} } } as unknown as RuntimeState['handle'],
    sessions: {
      list: () => [current, background],
      flush: async (session: Session) => { flushed.push(String(session.id)); return true; },
    } as unknown as SessionStore,
  });
  bindTestWindow(state, {
    session: background,
    handle: { async dispose() {}, agent: { session: background, cancel() {}, whenIdle: async () => {} } },
    snapshotBuilder: { dispose() { throw new Error('background surface boom'); } },
  });
  state.activeSessionId = 'current';
  const result = await teardown(state, { kind: 'disposed' }, logger);
  assert.equal(result.ok, false);
  assert.deepEqual(flushed.sort(), ['background', 'current']);
  assert.match(result.failures.join('\n'), /background surface dispose \(background\) failed: background surface boom/);
});

test('a synthetic throwing entry accessor is contained: the entry is dropped and cancel/drain/flush/native cleanup continue', async () => {
  // Product LiveSessionEntry objects are plain mutable data, so this throwing
  // getter is synthetic. It pins the baseline boundary: an unexpected throw
  // while disposing an entry must not leave the entry or the window selector
  // behind, and must not abort the rest of the ordered exit chain.
  let cancelled = 0;
  let drained = 0;
  let flushCalls = 0;
  let nativeDisposed = 0;
  const current = sessionOf('current');
  const state = stateOf({
    session: current,
    handle: { async dispose() {}, agent: { session: current, cancel() { cancelled += 1; }, whenIdle: async () => {} } } as unknown as RuntimeState['handle'],
    sessions: {
      list: () => [current],
      flush: async () => { flushCalls += 1; return true; },
    } as unknown as SessionStore,
    native: { dispose() { nativeDisposed += 1; } } as unknown as RuntimeState['native'],
  });
  const entry = windowOf(state)!;
  entry.submitLane.whenIdle = async () => { drained += 1; };
  Object.defineProperty(entry, 'disposeListener', {
    configurable: true,
    get() { throw new Error('synthetic entry accessor boom'); },
  });
  const result = await teardown(state, { kind: 'disposed' }, logger);
  assert.equal(result.ok, false);
  assert.match(result.failures.join('\n'), /surface dispose \(current\) failed: synthetic entry accessor boom/);
  assert.equal(state.activeSessionId, null, 'window selector is cleared even after the entry read throws');
  assert.equal(liveTableOf(state).has('current'), false, 'the throwing entry is still removed from the live table');
  assert.equal(cancelled, 1, 'the window agent is still cancelled');
  assert.equal(drained, 1, 'the submit lane is still drained');
  assert.equal(flushCalls, 1, 'the session is still flushed');
  assert.equal(nativeDisposed, 1, 'native cleanup still runs');
});

test('the public persistence read handle must cover the live tail', async () => {
  const events = [{ seq: 0 }, { seq: 1 }];
  const current = {
    id: 'current',
    seq: 2,
    snapshotEvents: () => events,
  } as unknown as Session;
  const state = stateOf({
    session: current,
    sessions: {
      list: () => [current],
      flush: async () => true,
    } as unknown as SessionStore,
    sessionPersistence: {
      flush: async () => {},
      open: async () => ({ read: async () => ({ events: [] }), close: async () => {} }),
      stat: async () => ({ formatStatus: 'current' }),
    },
  });
  const result = await teardown(state, { kind: 'disposed' }, logger);
  assert.equal(result.ok, false);
  assert.match(result.failures.join('\n'), /stored log tail undefined behind live session current \(expected seq 1\)/);
});

test('a stored tail at the live seq is accepted', async () => {
  const events = [{ seq: 0 }, { seq: 1 }];
  const current = {
    id: 'current',
    seq: 2,
    snapshotEvents: () => events,
  } as unknown as Session;
  const state = stateOf({
    session: current,
    sessions: {
      list: () => [current],
      flush: async () => true,
    } as unknown as SessionStore,
    sessionPersistence: {
      flush: async () => {},
      open: async () => ({
        read: async (offset?: number) => ({ events: offset === 1 ? [{ seq: 1 }] : [] }),
        close: async () => {},
      }),
    },
  });
  const result = await teardown(state, { kind: 'disposed' }, logger);
  assert.equal(result.ok, true);
});

test('a session appearing during the flush pass fails closed without a retry', async () => {
  const current = sessionOf('current');
  const late = sessionOf('late');
  let list = [current];
  let created = false;
  let flushCalls = 0;
  const state = stateOf({
    session: current,
    sessions: {
      list: () => list,
      flush: async () => {
        flushCalls += 1;
        if (!created) {
          created = true;
          list = [...list, late];
        }
        return true;
      },
    } as unknown as SessionStore,
    sessionPersistence: {
      flush: async () => {},
      open: async () => ({ read: async () => ({ events: [] }), close: async () => {} }),
    },
  });
  const result = await teardown(state, { kind: 'disposed' }, logger);
  assert.equal(result.ok, false);
  assert.equal(flushCalls, 1, 'late sessions are not retried in a loop');
  assert.match(result.failures.join('\n'), /live session appeared during flush and was not covered: late/);
});

test('teardown waits for an in-progress transition before flushing', async () => {
  const current = sessionOf('current');
  let release!: () => void;
  const transitionIdle = new Promise<void>((resolve) => { release = resolve; });
  let flushCalls = 0;
  const state = stateOf({
    session: current,
    sessions: {
      list: () => [current],
      flush: async () => { flushCalls += 1; return true; },
    } as unknown as SessionStore,
    transitionCoordinator: { whenIdle: () => transitionIdle } as unknown as RuntimeState['transitionCoordinator'],
  });
  const pending = teardown(state, { kind: 'disposed' }, logger);
  await new Promise((resolve) => setTimeout(resolve, 10));
  assert.equal(flushCalls, 0, 'flush must wait for the transition barrier');
  release();
  const result = await pending;
  assert.equal(result.ok, true);
  assert.equal(flushCalls, 1);
});

test('a stored header from an old artifact does not prove the live empty session', async () => {
  const current = {
    id: 'current',
    seq: 0,
    header: { version: 4, id: 'current', createdAt: 2, isSeeded: false },
    snapshotEvents: () => [],
  } as unknown as Session;
  const state = stateOf({
    session: current,
    sessions: {
      list: () => [current],
      flush: async () => true,
    } as unknown as SessionStore,
    sessionPersistence: {
      flush: async () => {},
      open: async () => ({
        header: { version: 4, id: 'current', createdAt: 1, isSeeded: false },
        read: async () => ({ events: [] }),
        close: async () => {},
      }),
      stat: async () => ({ formatStatus: 'current' }),
    },
  });
  const result = await teardown(state, { kind: 'disposed' }, logger);
  assert.equal(result.ok, false);
  assert.match(result.failures.join('\n'), /stored header createdAt differs from live session current/);
});

test('a pending empty live session without a materialization marker fails closed', async () => {
  const current = {
    id: 'current',
    seq: 0,
    header: { version: 4, id: 'current', createdAt: 1, isSeeded: false },
    snapshotEvents: () => [],
  } as unknown as Session;
  const state = stateOf({
    session: current,
    sessions: {
      list: () => [current],
      flush: async () => true,
    } as unknown as SessionStore,
    sessionPersistence: {
      flush: async () => {},
      open: async () => ({
        header: { version: 4, id: 'current', createdAt: 1, isSeeded: false },
        read: async () => ({ events: [] }),
        close: async () => {},
      }),
      stat: async () => ({}),
    },
  });
  const result = await teardown(state, { kind: 'disposed' }, logger);
  assert.equal(result.ok, false);
  assert.match(result.failures.join('\n'), /empty live session current has no materialization marker/);
});

test('normal quit keeps the window until losses in every session are confirmed unchanged', async (t) => {
  const root = new Context();
  t.after(() => root.fiber.dispose());
  const order: string[] = [];
  const notices: PresentationEvent[] = [];
  const session = sessionOf('main');
  const message = { id: 'id-a', content: 'private message' };
  const inbox = { nextTurn: [message], nextStep: [] };
  root.provide('appExit', (code: number) => { order.push('exit-' + code); });
  root.provide('agents', { list: () => [{ id: 'child', status: 'running' }] });
  const state = stateOf({
    session, tuiReady: true,
    native: {
      pushEvents: (events: PresentationEvent[]) => notices.push(...events),
      dispose: () => order.push('terminal'),
    } as unknown as RuntimeState['native'],
    sessions: {
      list: () => [session],
      flush: async () => { order.push('flush'); return true; },
    } as unknown as SessionStore,
    handle: {
      agent: { session, id: 'main', inbox, cancel: () => order.push('cancel'), whenIdle: async () => {} },
      async dispose() { order.push('release'); },
    } as unknown as RuntimeState['handle'],
    userTerminal: {
      activeSessionIds: () => ['terminal-session'],
      hideFor() {},
      async dispose() { order.push('shell'); },
    } as unknown as RuntimeState['userTerminal'],
  });
  const action = { type: 'quit' as const, values: { draftSessions: ['draft-session'], draftRevision: 1 } };
  handleTerminalAction(root, state, logger, action, null);
  assert.equal(state.disposed, false);
  assert.equal(state.inputStopped, false);
  const payload = notices[0]?.payload;
  assert.ok(payload && typeof payload === 'object' && !Array.isArray(payload));
  assert.equal(payload.quitCancelled, true);
  const text = String(payload.text);
  for (const name of ['child', 'main', 'terminal-session', 'draft-session']) assert.ok(text.includes(name), text);
  assert.ok(!text.includes(message.content));
  assert.ok(!JSON.stringify(state.quitConfirmation).includes(message.content));
  assert.deepEqual(order, []);
  assert.deepEqual(inbox.nextTurn, [message]);
  message.id = 'id-b';
  handleTerminalAction(root, state, logger, action, null);
  assert.equal(notices.length, 2);
  action.values.draftRevision++;
  handleTerminalAction(root, state, logger, action, null);
  assert.equal(notices.length, 3);
  assert.deepEqual(order, []);
  handleTerminalAction(root, state, logger, action, null);
  requestQuit(root, state, logger);
  await state.teardownRun;
  assert.deepEqual(order, ['shell', 'cancel', 'flush', 'release', 'terminal', 'exit-0']);
});

test('editing queued text or replacing an attachment under the same id invalidates quit', (t) => {
  t.mock.timers.enable({ apis: ['Date'] });
  const root = new Context();
  t.after(() => root.fiber.dispose());
  const text = { type: 'text', text: 'private content' };
  const file = { type: 'file', attachment: { attachmentId: 'private attachment' } };
  const inbox = { nextTurn: [{ id: 'q1', content: [text, file] }], nextStep: [] };
  root.provide('agents', { list: () => [{ id: 'child', status: 'idle', inbox }] });
  const state = stateOf({});
  assert.equal(confirmQuit(root, state), false);
  t.mock.timers.tick(9_999);
  text.text = 'private revision';
  assert.equal(confirmQuit(root, state), false);
  file.attachment.attachmentId = 'private replacement';
  assert.equal(confirmQuit(root, state), false);
  assert.doesNotMatch(JSON.stringify(state.quitConfirmation), /private/);
  assert.equal(confirmQuit(root, state), true);
  t.mock.timers.tick(10_000);
  assert.equal(confirmQuit(root, state), false);
});

test('editing an admitted prompt in its original lane slot requires a fresh quit warning', async (t) => {
  const root = new Context();
  t.after(() => root.fiber.dispose());
  const state = stateOf({});
  const { submitLane } = bindTestWindow(state)!;
  submitLane.enqueue(() => true, () => {}, error => assert.fail(String(error)), undefined,
    { id: 'q1', text: 'private draft' });
  assert.equal(confirmQuit(root, state), false);
  assert.equal(submitLane.editText('q1', 'private change'), true);
  assert.equal(confirmQuit(root, state), false);
  assert.doesNotMatch(JSON.stringify(state.quitConfirmation), /private/);
  assert.equal(confirmQuit(root, state), true);
  await submitLane.whenIdle();
});

test('draft changes under one owner invalidate confirmation inside and outside the quit window', (t) => {
  t.mock.timers.enable({ apis: ['Date'] });
  const root = new Context();
  t.after(() => root.fiber.dispose());
  const state = stateOf({});
  const drafts = { draftSessions: ['parent'], draftSignature: 'first' };
  assert.equal(confirmQuit(root, state, drafts), false);
  t.mock.timers.tick(9_999);
  drafts.draftSignature = 'edited';
  assert.equal(confirmQuit(root, state, drafts), false);
  t.mock.timers.tick(1);
  assert.equal(confirmQuit(root, state, drafts), true);
  t.mock.timers.tick(9_999);
  assert.equal(confirmQuit(root, state, drafts), false);
});

test('returning to a hidden member with the same draft cannot confirm the previous window’s quit', (t) => {
  const root = new Context();
  t.after(() => root.fiber.dispose());
  const state = stateOf({});
  const drafts = { draftSessions: ['member'], draftSignature: 'unchanged' };
  state.deliveredWindow = { sessionId: 'B', instance: 'b', generation: 1 };
  assert.equal(confirmQuit(root, state, drafts), false);
  state.deliveredWindow = { sessionId: 'A', instance: 'a', generation: 2 };
  assert.equal(confirmQuit(root, state, drafts), false);
  state.deliveredWindow = { ...state.deliveredWindow, generation: 3 };
  assert.equal(confirmQuit(root, state, drafts), false);
  assert.equal(confirmQuit(root, state, drafts), true);
  assert.equal(state.quitConfirmation, undefined);
});

test('a failed peripheral cleanup cannot strand the terminal or a running search', async () => {
  const controller = new AbortController();
  let disposals = 0;
  const state = stateOf({
    resumeSearch: { controller } as RuntimeState['resumeSearch'],
    mcpDiagnostics: { close() { throw new Error('diagnostic cleanup'); } } as unknown as RuntimeState['mcpDiagnostics'],
    native: { dispose() { disposals++; } } as unknown as RuntimeState['native'],
  });
  assert.deepEqual(await quit(state), [1]);
  assert.equal(controller.signal.aborted, true);
  assert.equal(disposals, 1);
  assert.equal(state.native, null);
});
