/**
 * B plan: exact-callId three-state origin + the durable
 * `subagent/catalog` refresh trigger.
 *
 * These tests exercise the real WorkSurfaceBridge and the real tracker. The
 * host-shape fixtures come from the pinned 0.2.1-rc.5 event/type declarations;
 * no host is booted here (the real-host chain is reproduced separately in the
 * investigation artifact and the acceptance report).
 */
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { SessionId } from '@deepseek-ai/dsh-session';
import { PresentationProjector } from '../src/projection.js';
import { WorkSurfaceBridge } from '../src/runtime/work-surfaces.js';
import { TaskOriginTracker } from '../src/runtime/task-origin.js';
import type { PresentationEvent } from '../src/types.js';

const agent = { id: 'parent', session: { id: SessionId('parent') } } as never;
const tick = () => new Promise((resolve) => setImmediate(resolve));

const toolCall = (callId: string, runInBackground?: boolean) => ({
  type: 'tool/call',
  data: {
    callId,
    name: 'bash',
    arguments: JSON.stringify({
      command: 'sleep 5',
      ...(runInBackground === undefined ? {} : { run_in_background: runInBackground }),
    }),
  },
});
const toolResult = (callId: string) => ({
  type: 'tool/result',
  data: { message: { source: { kind: 'tool', callId } } },
});
const registered = (jobId: string, callId?: string, rootCallId?: string) => ({
  type: 'job/registered',
  data: {
    jobId,
    owner: 'parent',
    kind: 'bash',
    label: jobId,
    startedAt: 1,
    ...(callId === undefined
      ? {}
      : { toolCall: { callId, rootCallId: rootCallId ?? callId } }),
  },
});
const runningJob = (id: string) => ({
  id,
  kind: 'bash',
  label: id,
  status: 'running',
  startedAt: 1,
  finishedAt: undefined,
  output: { total: 0, earliest: 0 },
});

test('origin: explicit background declaration is background before the call settles', () => {
  const tracker = new TaskOriginTracker();
  tracker.feed(toolCall('c1', true));
  tracker.feed(registered('j1', 'c1'));
  assert.equal(tracker.origin('j1'), 'background');
});

test('origin: an unsettled call without declaration is foreground', () => {
  const tracker = new TaskOriginTracker();
  tracker.feed(toolCall('c1', false));
  tracker.feed(registered('j1', 'c1'));
  assert.equal(tracker.origin('j1'), 'foreground');
});

test('origin: settling the call promotes foreground to background regardless of order', () => {
  for (const events of [
    [toolCall('c1', false), registered('j1', 'c1'), toolResult('c1')],
    [toolResult('c1'), registered('j1', 'c1'), toolCall('c1', false)],
  ]) {
    const tracker = new TaskOriginTracker();
    for (const event of events) tracker.feed(event);
    assert.equal(tracker.origin('j1'), 'background');
  }
});

test('origin: missing registration or callId stays unknown, never guessed', () => {
  const tracker = new TaskOriginTracker();
  tracker.feed(toolCall('c1', true));
  assert.equal(tracker.origin('unregistered'), 'unknown');
  tracker.feed(registered('j2'));
  assert.equal(tracker.origin('j2'), 'unknown');
  // A call id with no witnessed call is unknown (not foreground).
  tracker.feed(registered('j3', 'c-missing'));
  assert.equal(tracker.origin('j3'), 'unknown');
});

test('origin: nested root witness decides when the sub-call itself is unseen', () => {
  const tracker = new TaskOriginTracker();
  tracker.feed(toolCall('root', true));
  tracker.feed(registered('j1', 'ptc-1', 'root'));
  assert.equal(tracker.origin('j1'), 'background');
});

test('origin: PTC dispatch-start accepts the JSON-normalized argument object', () => {
  const tracker = new TaskOriginTracker();
  tracker.feed({
    type: 'tool/ptc-dispatch-start',
    data: { rootCallId: 'root', parentCallId: 'root', subCallId: 'sub', name: 'bash', arguments: { run_in_background: true } },
  });
  tracker.feed(registered('j1', 'sub', 'root'));
  assert.equal(tracker.origin('j1'), 'background');
});

test('origin: replay in reverse/duplicate order converges to the same state', () => {
  const events = [toolCall('c1', false), registered('j1', 'c1'), toolResult('c1')];
  const forward = new TaskOriginTracker();
  for (const event of events) forward.feed(event);
  const reverse = new TaskOriginTracker();
  for (const event of [...events].reverse()) reverse.feed(event);
  const duplicated = new TaskOriginTracker();
  for (const event of [...events, ...events].reverse()) duplicated.feed(event);
  assert.equal(forward.origin('j1'), 'background');
  assert.equal(reverse.origin('j1'), 'background');
  assert.equal(duplicated.origin('j1'), 'background');
});

function harness(initialSessionEvents: readonly unknown[]) {
  const pushed: PresentationEvent[] = [];
  const state = {
    jobs: [runningJob('j1')],
    descendants: [] as Array<Record<string, unknown>>,
    listCalls: 0,
    onChange: undefined as ((id: string) => void) | undefined,
  };
  let jobListener: ((event: unknown) => void) | undefined;
  const jobs = {
    list: () => state.jobs,
    get: () => state.jobs[0],
    kill: () => 'requested' as const,
    readAt: () => ({ chunks: [], next: 0, lossy: false }),
    events: {
      subscribe: (_filter: unknown, listener: (event: unknown) => void) => {
        jobListener = listener;
        return () => undefined;
      },
    },
    attachController: () => () => undefined,
  } as never;
  const bridge = new WorkSurfaceBridge({
    sessionId: 'parent',
    generation: 1,
    agent,
    jobs,
    subagents: {
      listDescendants: async () => {
        state.listCalls += 1;
        return state.descendants as never;
      },
      interrupt: () => undefined,
    },
    subscribeSubagents: (callback) => {
      state.onChange = callback;
      return () => undefined;
    },
    projector: () => new PresentationProjector(),
    push: (event) => pushed.push(event),
    live: () => true,
    initialSessionEvents: initialSessionEvents as never,
  });
  return {
    bridge,
    pushed,
    state,
    emitJobEvent: (event: unknown) => jobListener?.(event),
  };
}

function lastSnapshot(pushed: PresentationEvent[]) {
  return pushed.filter((event) => event.kind === 'work_surface_snapshot').at(-1)!;
}

test('bridge: initial origin comes from the authoritative durable replay', async () => {
  const { bridge, pushed } = harness([toolCall('c1', true), registered('j1', 'c1')]);
  await bridge.start();
  const job = (lastSnapshot(pushed).payload as { jobs: Array<{ origin: string }> }).jobs[0]!;
  assert.equal(job.origin, 'background');
  bridge.dispose();
});

test('bridge: foreground snapshot never grows an automatic pane, and promotion refreshes it', async () => {
  // No durable settle yet: the call is open, so the job is foreground.
  const { bridge, pushed } = harness([toolCall('c1', false), registered('j1', 'c1')]);
  await bridge.start();
  assert.equal(
    (lastSnapshot(pushed).payload as { jobs: Array<{ origin: string }> }).jobs[0]!.origin,
    'foreground',
  );
  // The tool result commits while the job is still live: promotion must
  // produce a fresh snapshot with origin=background.
  const before = pushed.length;
  bridge.ingestSessionEvent(toolResult('c1'));
  await tick();
  await tick();
  const snapshots = pushed.slice(before).filter((event) => event.kind === 'work_surface_snapshot');
  assert.ok(snapshots.length >= 1, 'a promotion refreshes the live snapshot');
  assert.equal(
    (lastSnapshot(pushed).payload as { jobs: Array<{ origin: string }> }).jobs[0]!.origin,
    'background',
  );
  bridge.dispose();
});

test('bridge: subagent/start refresh before the catalog append is healed by the catalog event', async () => {
  const { bridge, pushed, state } = harness([]);
  await bridge.start();
  // The host publishes `subagent/start` BEFORE the parent catalog row is
  // appended. A refresh from that edge alone sees no child (the real bug).
  state.descendants = [];
  state.onChange?.('child');
  await tick();
  assert.equal(
    (lastSnapshot(pushed).payload as { subagents: unknown[] }).subagents.length,
    0,
  );
  // The durable catalog append is the authoritative discovery fact. The live
  // `session/event` path feeds it to the bridge, which must re-enumerate.
  state.descendants = [{
    kind: 'child', id: 'child', activity: 'running', hasChildren: false,
    mode: 'continuable', label: 'probe', parentId: 'parent', depth: 1,
  }];
  bridge.ingestSessionEvent({ type: 'subagent/catalog', data: { childId: 'child' } });
  await tick();
  await tick();
  const subagents = (lastSnapshot(pushed).payload as {
    subagents: Array<{ id: string; activity: string }>;
  }).subagents;
  assert.deepEqual(subagents.map((row) => ({ id: row.id, activity: row.activity })), [
    { id: 'child', activity: 'running' },
  ]);
  bridge.dispose();
});

test('bridge: reseed rebuilds origin inputs after a transport gap', async () => {
  const { bridge, pushed } = harness([toolCall('c1', false), registered('j1', 'c1')]);
  await bridge.start();
  assert.equal(
    (lastSnapshot(pushed).payload as { jobs: Array<{ origin: string }> }).jobs[0]!.origin,
    'foreground',
  );
  bridge.reseed('parent', [toolCall('c1', false), registered('j1', 'c1'), toolResult('c1')]);
  await tick();
  await tick();
  assert.equal(
    (lastSnapshot(pushed).payload as { jobs: Array<{ origin: string }> }).jobs[0]!.origin,
    'background',
  );
  bridge.dispose();
});

test('bridge: a foreign-session gap reseed is rejected instead of clearing current origins', async () => {
  // A background LiveSessionEntry keeps its session/event listener after its
  // bridge is disposed; its seq gap must not seed the current window's tracker
  // with the background session's log (the 's cross-session bug).
  const { bridge, pushed, state } = harness([toolCall('c1', true), registered('j1', 'c1')]);
  await bridge.start();
  const before = (lastSnapshot(pushed).payload as { jobs: Array<{ origin: string }> }).jobs[0]!.origin;
  assert.equal(before, 'background');
  const listBefore = state.listCalls;
  assert.equal(
    bridge.reseed('background-session', [toolResult('c1')]),
    false,
    'a foreign session log is not authoritative for this bridge',
  );
  await tick();
  assert.equal(
    (lastSnapshot(pushed).payload as { jobs: Array<{ origin: string }> }).jobs[0]!.origin,
    'background',
    'the current origin survives the foreign gap',
  );
  assert.equal(state.listCalls, listBefore, 'a rejected reseed does not refresh');
  // The bridge's own full replay is still accepted.
  assert.equal(
    bridge.reseed('parent', [toolCall('c1', true), registered('j1', 'c1')]),
    true,
  );
  await tick();
  bridge.dispose();
});

test('bridge: unrelated tool calls do not trigger a full jobs+descendants refresh', async () => {
  const { bridge, pushed, state } = harness([toolCall('c1', false), registered('j1', 'c1')]);
  await bridge.start();
  // foreground live job: a relevant result would promote it, but unrelated
  // calls carry no live-job call and must be inert.
  assert.equal(
    (lastSnapshot(pushed).payload as { jobs: Array<{ origin: string }> }).jobs[0]!.origin,
    'foreground',
  );
  const snapshotsBefore = pushed.length;
  const listsBefore = state.listCalls;
  for (let i = 0; i < 10; i += 1) {
    bridge.ingestSessionEvent(toolCall(`unrelated-${i}`, true));
  }
  await tick();
  await tick();
  assert.equal(state.listCalls, listsBefore, 'unrelated tool calls do not enumerate descendants');
  assert.equal(pushed.length, snapshotsBefore, 'unrelated tool calls do not push snapshots');

  // A result for the live job's own call DOES change its origin and refreshes.
  bridge.ingestSessionEvent(toolResult('c1'));
  await tick();
  await tick();
  assert.equal(state.listCalls, listsBefore + 1, 'the relevant promotion refreshes once');
  assert.equal(
    (lastSnapshot(pushed).payload as { jobs: Array<{ origin: string }> }).jobs[0]!.origin,
    'background',
  );
  bridge.dispose();
});

test('origin: forgetJob reclaims the creating witness on job removal', () => {
  const tracker = new TaskOriginTracker();
  tracker.feed(toolCall('c1', true));
  tracker.feed(registered('j1', 'c1'));
  assert.equal(tracker.origin('j1'), 'background');
  assert.deepEqual(tracker.jobCalls('j1'), { callId: 'c1', rootCallId: 'c1' });
  tracker.forgetJob('j1');
  assert.equal(tracker.origin('j1'), 'unknown');
  assert.equal(tracker.jobCalls('j1'), undefined);
  assert.equal(tracker.knownJobs(), 0);
});


test('bridge: output pulses feed C5 only and never enumerate descendants', async () => {
  const { bridge, pushed, state, emitJobEvent } = harness([
    toolCall('c1', true),
    registered('j1', 'c1'),
  ]);
  await bridge.start();
  const snapshotsBefore = pushed.length;
  const listsBefore = state.listCalls;
  for (let i = 0; i < 10; i += 1) {
    emitJobEvent({
      type: 'output',
      job: runningJob('j1'),
      chunk: { at: i, text: `chunk-${i}` },
    });
  }
  await tick();
  await tick();
  assert.equal(state.listCalls, listsBefore, 'output pulses do not enumerate descendants');
  assert.equal(pushed.length, snapshotsBefore, 'output pulses do not push task snapshots');
  bridge.dispose();
});

test('bridge: recursive descendant watchers discover a grandchild catalog and its end', async () => {
  const pushed: PresentationEvent[] = [];
  let descendants: Array<Record<string, unknown>> = [{
    kind: 'child', id: 'child', parentId: 'parent', depth: 1,
    activity: 'running', hasChildren: false, mode: 'continuable', label: 'child',
  }];
  let listCalls = 0;
  const childSession = { id: SessionId('child') };
  const listeners = new Map<string, Array<(...args: never[]) => void>>();
  const childAgent = {
    id: 'child',
    session: childSession,
    ctx: {
      on: (name: string, listener: (...args: never[]) => void) => {
        const list = listeners.get(name) ?? [];
        list.push(listener);
        listeners.set(name, list);
        return () => {
          listeners.set(name, (listeners.get(name) ?? []).filter((entry) => entry !== listener));
        };
      },
    },
  };
  const bridge = new WorkSurfaceBridge({
    sessionId: 'parent',
    generation: 1,
    agent,
    agents: { get: (id: never) => (String(id) === 'child' ? childAgent as never : undefined) },
    subagents: {
      listDescendants: async () => {
        listCalls += 1;
        return descendants as never;
      },
      interrupt: () => undefined,
    },
    projector: () => new PresentationProjector(),
    push: (event) => pushed.push(event),
    live: () => true,
  });
  await bridge.start();
  assert.ok(listeners.get('session/event')?.length, 'the running child session is watched');
  assert.ok(listeners.get('subagent/start')?.length, 'the child lifecycle is watched');

  // The grandchild's own catalog append on the CHILD session is the
  // authoritative discovery fact (its start edge is parent-scoped, not root).
  descendants = [
    ...descendants,
    { kind: 'child', id: 'grand', parentId: 'child', depth: 2, activity: 'running', hasChildren: false, mode: 'continuable', label: 'grand' },
  ];
  for (const listener of listeners.get('session/event') ?? []) {
    (listener as (session: unknown, event: unknown) => void)(childSession, {
      type: 'subagent/catalog',
      data: { childId: 'grand' },
    });
  }
  await tick();
  await tick();
  assert.ok(listCalls >= 2, 'the child catalog edge re-enumerates the root');
  assert.deepEqual(
    (lastSnapshot(pushed).payload as { subagents: Array<{ id: string; depth: number }> }).subagents
      .map((row) => ({ id: row.id, depth: row.depth })),
    [{ id: 'child', depth: 1 }, { id: 'grand', depth: 2 }],
  );

  // A foreign session's catalog on the same listener is ignored.
  const beforeForeign = listCalls;
  for (const listener of listeners.get('session/event') ?? []) {
    (listener as (session: unknown, event: unknown) => void)({ id: SessionId('other') }, {
      type: 'subagent/catalog',
      data: { childId: 'foreign' },
    });
  }
  await tick();
  assert.equal(listCalls, beforeForeign, 'a foreign session catalog never refreshes this bridge');

  // The grandchild's end edge is observed on the parent child and flips the row.
  descendants = descendants.map((row) =>
    row.id === 'grand' ? { ...row, activity: 'inactive' } : row,
  );
  for (const listener of listeners.get('subagent/end') ?? []) {
    (listener as (info: { id: string }) => void)({ id: 'grand' });
  }
  await tick();
  await tick();
  const grand = (lastSnapshot(pushed).payload as {
    subagents: Array<{ id: string; activity: string }>;
  }).subagents.find((row) => row.id === 'grand');
  assert.equal(grand?.activity, 'inactive');
  bridge.dispose();
});
