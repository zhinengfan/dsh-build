import { test } from 'node:test';
import assert from 'node:assert/strict';
import { SessionId } from '@deepseek-ai/dsh-session';
import { SubagentRunId } from '@deepseek-ai/dsh-subagent';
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
  owner: 'parent',
  kind: 'bash',
  label: id,
  status: 'running',
  startedAt: 1,
  finishedAt: undefined,
  output: { total: 0, earliest: 0 },
});

test('ordinary calls stay ordinary regardless of arguments, completion and replay order', () => {
  for (const declared of [undefined, true, false]) {
    const events = [toolCall('c', declared), registered('j', 'c'), toolResult('c')];
    const tracker = new TaskOriginTracker();
    tracker.seed([...events].reverse().concat(events));
    assert.equal(tracker.origin('parent', 'j'), 'tool');
    assert.equal(tracker.origin('other', 'j'), 'unknown');
    assert.equal([...tracker.history()].length, 1);
  }
});

test('PTC uses the exact subcall or its root without promoting unrelated commands', () => {
  for (const type of ['tool/ptc-dispatch-start', 'tool/ptc-dispatch']) {
    const tracker = new TaskOriginTracker();
    tracker.feed(registered('exact', 's1', 'root'));
    tracker.feed(registered('other', 's2', 'root'));
    tracker.feed(registered('ordinary', 'normal'));
    tracker.feed(registered('missing'));
    tracker.feed({ type, data: { subCallId: 's1', rootCallId: 'root', arguments: { run_in_background: true } } });
    assert.equal(tracker.origin('parent', 'exact'), 'ptc');
    assert.equal(tracker.origin('parent', 'other'), 'ptc');
    assert.equal(tracker.origin('parent', 'ordinary'), 'tool');
    assert.equal(tracker.origin('parent', 'missing'), 'unknown');
    tracker.forget('parent', 'other');
    assert.equal(tracker.origin('parent', 'other'), 'unknown');
    assert.equal(tracker.origin('parent', 'exact'), 'ptc');
  }
});

test('copied history is keyed by owner and id, reverse registration never revokes settlement', () => {
  const tracker = new TaskOriginTracker();
  const job = registered('same', 'c');
  const done = { type: 'job/settled', data: { ...job.data, status: 'completed', finishedAt: 7 } };
  const copied = { ...job, data: { ...job.data, owner: 'earlier', toolCall: undefined } };
  tracker.seed([done, job, copied, done, copied]);
  assert.equal(tracker.origin('parent', 'same'), 'tool');
  assert.equal(tracker.origin('earlier', 'same'), 'unknown');
  assert.equal([...tracker.history()].length, 2);
  assert.deepEqual([...tracker.history()][0], done.data);
  tracker.inRegistry('parent', 'same');
  assert.deepEqual([...tracker.history()].map(f => f.owner), ['earlier']);
  tracker.seed([{ ...done, seq: 9 }], 9);
  assert.deepEqual([...tracker.history()], [], 'a live append does not become history during resync');
});

function harness(initialSessionEvents: readonly unknown[]) {
  const pushed: PresentationEvent[] = [];
  const state = {
    jobs: [runningJob('j1')],
    descendants: [] as Array<Record<string, unknown>>,
    listCalls: 0,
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

test('bridge: initial ownership and source come from registry and durable replay respectively', async () => {
  const { bridge, pushed } = harness([toolCall('c1', true), registered('j1', 'c1')]);
  await bridge.start();
  const { jobs } = lastSnapshot(pushed).payload as { jobs: Array<{ origin: string; scope: string }> };
  assert.deepEqual(jobs.map(j => [j.origin, j.scope]), [['tool', 'current']]);
  bridge.dispose();
});

test('bridge: attached alone hides a row even after a tool result, detach needs no result', async () => {
  const { bridge, pushed, state, emitJobEvent } = harness([toolCall('c1', true), registered('j1', 'c1')]);
  const foreground = { ...runningJob('j1'), attached: true };
  state.jobs = [foreground];
  await bridge.start();
  bridge.ingestSessionEvent(toolResult('c1'));
  assert.deepEqual((lastSnapshot(pushed).payload as { jobs: unknown[] }).jobs, []);
  emitJobEvent({ type: 'detached', job: runningJob('j1') });
  assert.equal((lastSnapshot(pushed).payload as { jobs: unknown[] }).jobs.length, 1);
  bridge.dispose();
});

test('bridge: subagent/start refresh before the catalog append is healed by the catalog event', async () => {
  const { bridge, pushed, state } = harness([]);
  await bridge.start();
  // The host publishes `subagent/start` BEFORE the parent catalog row is
  // appended. A refresh from that edge alone sees no child (the real bug).
  state.descendants = [];
  bridge.noteEdge({ id: SessionId('child'), runId: SubagentRunId('a'), provider: 'spawn',
    parentSessionId: SessionId('parent'), local: true });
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

test('bridge: only this instance’s session can reseed lost provenance', async () => {
  const { bridge, pushed, state } = harness([]);
  await bridge.start();
  const origin = () => (lastSnapshot(pushed).payload as { jobs: Array<{ origin: string }> }).jobs[0]!.origin;
  assert.equal(origin(), 'unknown');
  const before = state.listCalls;
  assert.equal(bridge.reseed('other', [registered('j1', 'c1')]), false);
  await tick();
  assert.equal(origin(), 'unknown');
  assert.equal(state.listCalls, before);
  assert.equal(bridge.reseed('parent', [registered('j1', 'c1')]), true);
  await tick();
  assert.equal(origin(), 'tool');
  bridge.dispose();
});

test('bridge: unrelated calls and late source metadata never enumerate descendants', async () => {
  const { bridge, pushed, state } = harness([registered('j1', 's', 'r')]);
  await bridge.start();
  const before = pushed.length;
  const lists = state.listCalls;
  for (let i = 0; i < 10; i++) {
    bridge.ingestSessionEvent(toolCall(String(i), true));
    bridge.ingestSessionEvent(toolResult(String(i)));
  }
  assert.equal(pushed.length, before);
  bridge.ingestSessionEvent({ type: 'tool/ptc-dispatch', data: { rootCallId: 'r', subCallId: 's' } });
  assert.equal(pushed.length, before + 1);
  assert.equal((lastSnapshot(pushed).payload as { jobs: Array<{ origin: string }> }).jobs[0]!.origin, 'ptc');
  assert.equal(state.listCalls, lists);
  bridge.dispose();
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
      type: 'output', owner: SessionId('parent'), id: 'j1', total: i + 1,
    });
  }
  await tick();
  await tick();
  assert.equal(state.listCalls, listsBefore, 'output pulses do not enumerate descendants');
  assert.equal(pushed.length, snapshotsBefore, 'output pulses do not push task snapshots');
  bridge.dispose();
});

test('bridge: the child catalog discovers a grandchild and the root lifecycle supplies its result', async () => {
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
      rootOf: () => agent,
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
  assert.equal(listeners.has('subagent/start'), false);
  assert.equal(listeners.has('subagent/end'), false);
  const nested = { id: SessionId('grand'), parentSessionId: SessionId('child'), provider: 'spawn',
    local: true, runId: SubagentRunId('run-grand') };
  bridge.noteEdge(nested);
  await tick();

  // The grandchild's own catalog append on the CHILD session is the
  // authoritative discovery fact after the earlier root-scoped start.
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

  // RC.2 dispatches the end to the same tree root that received the start.
  descendants = descendants.map((row) =>
    row.id === 'grand' ? { ...row, activity: 'inactive' } : row,
  );
  bridge.noteEdge({ ...nested, stopReason: 'completed', lastAssistantMessage: [{ type: 'text', text: 'nested result' }] });
  await tick();
  await tick();
  const grand = (lastSnapshot(pushed).payload as {
    subagents: Array<{ id: string; activity: string; result?: unknown }>;
  }).subagents.find((row) => row.id === 'grand');
  assert.equal(grand?.activity, 'inactive');
  assert.deepEqual(grand?.result, { stopReason: 'completed', hasOutput: true, text: 'nested result' });
  bridge.dispose();
});
