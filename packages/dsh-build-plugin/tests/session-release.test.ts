import assert from 'node:assert/strict';
import { test, type TestContext } from 'node:test';
import { Context, type Logger } from '@deepseek-ai/cordis';
import type { AgentHandle } from '@deepseek-ai/dsh-agent';
import { SessionId, type Session } from '@deepseek-ai/dsh-session';
import { composeRuntimeCallbacks } from '../src/index.js';
import { bindSessionRelease } from '../src/runtime/session-release.js';
import { ensureLiveEntry } from '../src/runtime/live-entry.js';
import { liveTableOf, type RuntimeState } from '../src/runtime/state.js';
import { acceptsNativeAction } from '../src/runtime/window-control.js';
import { releaseResumeSnapshot } from '../src/runtime/resume-picker-runtime.js';
import type { PresentationEvent } from '../src/types.js';

function deferred() {
  let resolve!: () => void;
  const promise = new Promise<void>(done => { resolve = done; });
  return { promise, resolve };
}

function harness(t: TestContext) {
  const ctx = new Context();
  const events: PresentationEvent[] = [];
  const calls: string[] = [];
  const logger = { info() {}, warn() {}, error() {}, debug() {} } as unknown as Logger;
  const wait = new Map<string, Promise<void>>();
  const state = {
    disposed: false, inputStopped: false, tuiReady: true,
    activeSessionId: null, deliveredWindow: null, resumePickerWatch: null, resumePickerRevision: 0,
    resumePickerFrameRevision: 0, resumeSearch: null,
    native: { pushEvents: (batch: PresentationEvent[]) => events.push(...batch) },
    sessions: {
      list: () => [], get: () => undefined,
      async flush(session: Session) { calls.push('flush ' + session.id); return session.id !== 'bad'; },
    },
    mcpDiagnostics: { close() { calls.push('mcp'); } },
  } as unknown as RuntimeState;
  bindSessionRelease(ctx, state, logger);
  t.after(async () => {
    state.disposed = true;
    releaseResumeSnapshot(state);
    await ctx.fiber.dispose();
  });
  function add(id: string, pane = state) {
    const session = { id: SessionId(id), seq: 1, header: { id }, snapshotEvents: () => [] };
    const handle = {
      agent: { id, session, cancel() { calls.push('cancel ' + id); }, async whenIdle() { await wait.get(id); } },
      async dispose() { calls.push('release ' + id); },
    } as unknown as AgentHandle;
    const entry = ensureLiveEntry(pane, handle);
    entry.disposeListener = () => { calls.push('unlisten ' + id); return true; };
    entry.fileReferenceQuery = { revision: 1, controller: new AbortController() };
    return entry;
  }
  const active = add('main');
  state.activeSessionId = active.sessionId;
  const origin = { sessionId: active.sessionId, instance: active.instance, generation: 4, pane: 'main' as const };
  state.deliveredWindow = origin;
  const stop = (...ids: string[]) => ctx.parallel('workspace/session-stop', { sessionIds: ids.map(id => SessionId(id)) });
  const gone = (...ids: string[]) => ctx.parallel('workspace/session-deleted', { sessionIds: ids.map(id => SessionId(id)) });
  return { ctx, calls, wait, events, state, add, active, origin, stop, gone };
}

test('one stop fan-out joins duplicate notifications, ignores foreign sessions and drains each owner independently', async t => {
  const { calls, wait, events, state, add, active, stop } = harness(t);
  const slow = add('slow');
  const signal = slow.fileReferenceQuery!.controller.signal;
  add('fast');
  const untouched = add('other');
  const barrier = deferred();
  wait.set('slow', barrier.promise);
  const first = stop('slow', 'fast', 'foreign', 'slow');
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(signal.aborted, true);
  assert.deepEqual(calls.filter(c => c.startsWith('release ')), ['release fast']);
  let done = false;
  const duplicate = stop('slow', 'foreign').then(() => { done = true; });
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(done, false, 'the second stop also waits after detachment');
  assert.equal(liveTableOf(state).get('main'), active);
  assert.equal(liveTableOf(state).get('other'), untouched);
  assert.equal(state.releasedWindow, undefined);
  assert.ok(!calls.includes('mcp'));
  barrier.resolve();
  await Promise.all([first, duplicate]);
  await stop('fast', 'slow');
  assert.equal(state.releases?.size, 0);
  for (const id of ['slow', 'fast']) {
    assert.deepEqual(calls.filter(c => c.endsWith(' ' + id)), ['unlisten ', 'cancel ', 'flush ', 'release '].map(p => p + id));
  }
  assert.equal(calls.length, 8);
  assert.equal(events.some(e => (e.payload as { deleted?: boolean }).deleted), false);
});

test('only the matching root can quit during release, and released exit arguments settle as refused', async t => {
  const { ctx, state, active, events, stop, origin } = harness(t);
  const stopped = stop('main');
  assert.equal(state.releases?.has(active.handle), true);
  assert.equal(acceptsNativeAction(state, { type: 'quit', origin }), true);
  assert.equal(acceptsNativeAction(state, { type: 'quit', origin: { ...origin, instance: 'old' } }), false);
  assert.equal(acceptsNativeAction(state, { type: 'submit', origin, submissionId: 'q', attempt: 1, text: 'old' }), false);
  await stopped;
  const callbacks = composeRuntimeCallbacks(ctx, { batchDelayMs: 0 }, state, {} as Logger);
  for (const line of ['/quit foo', '/exit\tbar']) {
    assert.ok(callbacks.onAction({ type: 'command-submit', origin, line, submissionId: line, attempt: 1 }));
    assert.equal(events.at(-1)?.kind, 'submission-receipt');
    assert.partialDeepStrictEqual(events.at(-1)?.payload, {
      submissionId: line, instance: active.instance, attempt: 1, acceptance: 'not-accepted',
    });
    assert.equal(state.disposed, false);
  }
  assert.equal(acceptsNativeAction(state, { type: 'command-submit', origin, line: '/quit-later' }), false);
});

test('a stopped source still owns its published window while rollback leaves it unbound', async t => {
  const { events, state, stop, add, origin, active } = harness(t);
  add('other');
  state.activeSessionId = null;
  await stop('other');
  assert.equal(state.releasedWindow, undefined);
  await stop(active.sessionId);
  assert.deepEqual(state.releasedWindow, { ...origin, deleted: false });
  const release = events.find(e => e.kind === 'session_released' && e.sessionId === active.sessionId);
  assert.partialDeepStrictEqual(release?.payload, { instance: active.instance, deleted: false });
  assert.ok((release?.payload as { notice?: string }).notice?.includes(active.sessionId));
  assert.equal(liveTableOf(state).size, 0);
});

test('a host deadline leaves the current window read-only until a separate deletion notice names it', async t => {
  const { wait, events, state, stop, gone, origin } = harness(t);
  const gate = deferred();
  wait.set('main', gate.promise);
  const stopped = stop('main');
  const result = await Promise.race([stopped.then(() => 'stopped'), new Promise(resolve => setImmediate(resolve, 'timeout'))]);
  assert.equal(result, 'timeout');
  assert.equal(state.activeSessionId, null);
  assert.equal(state.releasedWindow?.deleted, false);
  assert.equal(acceptsNativeAction(state, { type: 'submit', text: 'must stay local', origin, submissionId: 'X', attempt: 1 }), false);
  assert.equal(acceptsNativeAction(state, { type: 'copy', text: 'draft', origin }), true);
  assert.equal(acceptsNativeAction(state, { type: 'quit', origin }), true);
  assert.equal(acceptsNativeAction(state, { type: 'resume-apply', requestId: 'resume-1', origin, sessionId: 'other' }), true);
  assert.equal(acceptsNativeAction(state, { type: 'resume-archive', origin, sessionId: 'other' }), false);
  const deletion = { type: 'resume-delete', origin, sessionId: 'main', requestId: 'request' } as const;
  assert.equal(acceptsNativeAction(state, { ...deletion, scope: 'refresh' }), true);
  assert.equal(acceptsNativeAction(state, { ...deletion, scope: 'confirm' }), false);
  assert.equal(acceptsNativeAction(state, { ...deletion, scope: 'prepare', snapshotId: 1, revision: 1 }), false);
  assert.equal(acceptsNativeAction(state, { ...deletion, scope: 'refresh', origin: { ...origin, generation: 3 } }), false);
  gate.resolve();
  await stopped;
  await gone('foreign');
  assert.equal(state.releasedWindow?.deleted, false);
  await gone('main');
  assert.equal(state.releasedWindow?.deleted, true);
  assert.deepEqual(events.filter(e => e.kind === 'session_released').map(e => (e.payload as { deleted: boolean }).deleted), [false, true]);
});

test('new handle with the same ID cannot be taken by a late release or inherit the old watermark', async t => {
  const { state, stop, wait, add, calls } = harness(t);
  const old = add('again');
  state.sessionWatermarks = new Map([['again', 901]]);
  const gate = deferred();
  wait.set('again', gate.promise);
  const release = stop('again');
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(state.sessionWatermarks.has('again'), false);
  const fresh = add('again');
  state.sessionWatermarks.set('again', 2);
  const duplicate = stop('again', 'foreign');
  gate.resolve();
  await Promise.all([release, duplicate]);
  assert.notEqual(old.instance, fresh.instance);
  assert.equal(liveTableOf(state).get('again'), fresh);
  assert.equal(state.sessionWatermarks.get('again'), 2);
  assert.equal(calls.filter(c => c === 'release again').length, 1);
  await stop('again');
  assert.equal(calls.filter(c => c === 'release again').length, 2);
});

test('a failed flush still frees the writer, finishes siblings and never confirms a deletion', async t => {
  const { state, stop, add, calls } = harness(t);
  add('bad');
  add('ok');
  await assert.rejects(stop('bad', 'ok'), error => {
    assert.ok(error instanceof AggregateError);
    assert.match(error.errors[0].errors[0].errors[0].message, /Flush unproven for bad/);
    return true;
  });
  assert.deepEqual(calls.filter(c => c.startsWith('release')).sort(), ['release bad', 'release ok']);
  assert.equal(state.releasedWindow, undefined);
  assert.equal(state.activeSessionId, 'main');
});

test('a broken window disposer cannot pin its session writer or leave stale lookups running', async t => {
  const { state, active, stop, calls } = harness(t);
  const query = active.fileReferenceQuery!.controller;
  state.mcpDiagnostics!.close = () => { throw new Error('closed diagnostics'); };
  const pending = state.resumeFrameRead = new AbortController();
  await assert.rejects(stop('main'));
  assert.equal(state.activeSessionId, null);
  assert.equal(state.releasedWindow?.deleted, false);
  assert.ok(pending.signal.aborted && query.signal.aborted);
  assert.equal(liveTableOf(state).size, 0);
  assert.deepEqual(calls, ['unlisten main', 'cancel main', 'flush main', 'release main']);
});

test('a named drawer releases its own handle, leaving the parent and another drawer intact', async t => {
  const { state, active, stop, add, calls } = harness(t);
  const pane = { activeSessionId: 'side' } as RuntimeState;
  const child = add('side', pane);
  const sibling = add('other-side', { activeSessionId: null } as RuntimeState);
  const sides = new Set([child, sibling]);
  state.sideChats = {
    *creating(): Generator<Promise<void>> {}, detachParent() { return false; },
    *owned() {
      for (const entry of sides) yield {
        parentId: active.sessionId, handle: entry.handle, opening: entry.instance, pane, released() {},
        async detach() { sides.delete(entry); return { pane, failures: [] }; },
      };
    },
  } as unknown as RuntimeState['sideChats'];
  await stop('foreign', 'side');
  assert.equal(liveTableOf(state).get('main'), active);
  assert.deepEqual([...sides], [sibling]);
  assert.equal(pane.disposed, true);
  assert.deepEqual(calls, ['unlisten side', 'cancel side', 'flush side', 'release side']);
  await stop('main');
  assert.equal(sides.has(sibling), true);
});
