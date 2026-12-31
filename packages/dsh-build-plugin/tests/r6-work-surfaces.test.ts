import { projectionRead } from './helpers/projections.js';
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { mkdirSync, mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { ConfigStore } from '../src/config/scopes.js';
import { updateWorkspaceSection, workspaceSettingsPath } from '../src/config/workspace.js';
import { SessionId } from '@deepseek-ai/dsh-session';
import { PresentationProjector } from '../src/projection.js';
import { Context } from '@deepseek-ai/cordis';
import { SubagentRunId } from '@deepseek-ai/dsh-subagent';
import { MemberRuns, subscribeMemberRuns } from '../src/runtime/team-session.js';
import { jobKey } from '../src/runtime/task-origin.js';
import { WorkSurfaceBridge } from '../src/runtime/work-surfaces.js';
import { handleWorkSurfaceAction } from '../src/actions/surfaces.js';
import type { PresentationEvent } from '../src/types.js';

const agent = { id: 'parent', session: { id: SessionId('parent') } } as never;

test('R6 todo/write keeps the official whole-list payload through the product projector', () => {
  const todos = [
    { content: '探测 rc.1 seam', status: 'completed' },
    { content: '实施 Tasks Pane', status: 'in_progress' },
    { content: '收口 PTY', status: 'pending' },
  ];
  const projected = new PresentationProjector().fold([
    { seq: 7, time: 1_788_525_600_000, type: 'todo/write', data: { todos } },
  ] as never);
  assert.deepEqual(projected, [{
    seq: 7,
    kind: 'todo_write',
    payload: { todos },
    time: 1_788_525_600_000,
  }]);
});

test('R6 snapshot forwards complete jobs/descendants without consuming output', async () => {
  const pushed: PresentationEvent[] = [];
  let reads = 0;
  let attached = 0;
  const listCallers: unknown[] = [];
  // 0.1.7-rc.2 JobView shape: `owner` (was `ownerSession`), no `reported`,
  // plus the output ring coordinates.
  const snapshot = {
    id: 'bash-1', kind: 'plugin-kind', label: 'sleep 1', outputLimitBytes: 4096,
    owner: SessionId('parent'), status: 'running', detail: 'warming',
    startedAt: 1000, finishedAt: undefined,
    output: { total: 0, earliest: 0 },
  };
  const jobs = {
    list: (caller?: unknown) => { listCallers.push(caller); return [snapshot]; },
    get: () => { reads += 1; return snapshot; },
    kill: () => 'requested' as const,
    events: { subscribe: () => () => undefined },
    attachController: () => { attached += 1; return () => { attached -= 1; }; },
  } as never;
  const bridge = new WorkSurfaceBridge({
    sessionId: 'parent', generation: 4, agent, jobs,
    subagents: {
      listDescendants: async () => [
        { kind: 'child', id: 'child', mode: 'continuable', label: '研究', activity: 'running', hasChildren: false, parentId: 'parent', depth: 1 },
        { kind: 'diagnostic', id: 'old', reason: 'corrupt', parentId: 'parent', depth: 1 },
      ],
      interrupt: () => undefined,
    },
    projector: () => new PresentationProjector(),
    push: (event) => pushed.push(event), live: () => true,
  });
  await bridge.start();
  assert.equal(attached, 1);
  assert.equal(reads, 0, 'snapshot list never calls get/read');
  assert.deepEqual(listCallers, [SessionId('parent')], 'list is called with this session id as caller');
  assert.deepEqual(pushed[0]?.payload, {
    sessionId: 'parent', generation: 4, revision: 1, initial: true,
    jobs: [{ id: 'bash-1', rowKey: '["parent","bash-1"]', scope: 'current', kind: 'plugin-kind', label: 'sleep 1', origin: 'unknown', outputLimitBytes: 4096, owner: 'parent', status: 'running', detail: 'warming', startedAt: 1000, output: { total: 0, earliest: 0 } }],
    subagents: [
      { kind: 'child', id: 'child', parentId: 'parent', depth: 1, activity: 'running', hasChildren: false, mode: 'continuable', label: '研究' },
      { kind: 'diagnostic', id: 'old', parentId: 'parent', depth: 1, reason: 'corrupt' },
    ],
    counts: { members: 1, oneShot: 0, external: 0 },
    team: { enabled: false, available: false, saving: false, tasks: [] },
  });
  bridge.dispose();
  assert.equal(attached, 0);
});

// A legal host may provide jobs without Team/subagents: the product still needs
// one workbench entry whose Commands tab hosts those jobs, so every snapshot
// carries an honest unavailable Team block (never an omitted segment that made
// the retired Tasks pane reappear).
test('R6 snapshot publishes an unavailable Team block when the host has no Team surface', async () => {
  const pushed: PresentationEvent[] = [];
  const job = {
    id: 'bash-1', kind: 'bash', label: 'sleep 1', outputLimitBytes: 4096,
    owner: SessionId('parent'), status: 'running',
    startedAt: 1000, finishedAt: undefined,
    output: { total: 0, earliest: 0 },
  };
  const bridge = new WorkSurfaceBridge({
    sessionId: 'parent', generation: 5, agent,
    jobs: {
      list: () => [job],
      get: () => job,
      kill: () => 'requested' as const,
      events: { subscribe: () => () => undefined },
      attachController: () => () => undefined,
    } as never,
    projector: () => new PresentationProjector(),
    push: (event) => pushed.push(event), live: () => true,
  });
  await bridge.start();
  const payload = pushed[0]!.payload as {
    jobs: Array<{ id: string }>;
    team: { enabled: boolean; available: boolean; saving: boolean; tasks: unknown[] };
  };
  assert.deepEqual(payload.team, { enabled: false, available: false, saving: false, tasks: [] });
  assert.deepEqual(payload.jobs.map((entry) => entry.id), ['bash-1'], 'background jobs stay visible without Team');
  bridge.dispose();
});

test('R6 transcript uses PresentationProjector.fold, preserves unknown, and releases lease', async () => {
  const pushed: PresentationEvent[] = [];
  let released = 0;
  const bridge = new WorkSurfaceBridge({
    sessionId: 'parent', generation: 2, agent,
    subagents: {
      listDescendants: async () => [{ kind: 'child', id: 'child', mode: 'continuable', label: 'child', activity: 'inactive', hasChildren: false, parentId: 'parent', depth: 1 }],
      interrupt: () => undefined,
    },
    sessionQuery: {
      // 0.1.5-rc.1: `readSession` (detached, dispose-free) replaced the removed
      // `sessionPersistence.prepare()`; the work-surface bridge itself only
      // uses `observeSession`.
      readSession: async () => ({ events: [] }),
      observeSession: async () => ({
        header: { id: 'child' },
        events: [
          { seq: 0, time: 123, type: 'plugin/custom', data: { intact: true } },
          // Tool events must fold via the GENERIC fallback in the child
          // transcript: the parent's ToolPresenter is never applied to a
          // different session's events (contract §5), so the raw `data`
          // rides through verbatim and the child's callId can never enter
          // the parent's pairing map.
          { seq: 1, time: 124, type: 'tool/call', data: { name: 'bash', callId: 'call_child_1', arguments: '{"command":"ls"}' } },
          // 0.1.7-rc.2 producer shape: role-'tool' ToolResultMessage, flat content.
          { seq: 2, time: 125, type: 'tool/result', data: { turn: 1, step: 1, message: { id: 'm1', role: 'tool', source: { kind: 'tool', callId: 'call_child_1' }, toolCallId: 'call_child_1', isError: false, content: [{ type: 'text', text: 'AGENTS.md' }] } } },
          { seq: 3, time: 126, type: 'tool/call', data: { name: 'apply_patch', callId: 'patch', arguments: JSON.stringify({input: '*** Begin Patch\n*** Delete File: old\n*** End Patch'}) } },
        ] as never,
        [Symbol.dispose]: () => { released += 1; },
      }),
    },
    projector: () => new PresentationProjector(),
    push: (event) => pushed.push(event), live: () => true,
  });
  await bridge.start();
  await bridge.openTranscript('child');
  const transcript = pushed.find((event) => event.kind === 'subagent_transcript');
  const events = (transcript?.payload as unknown as unknown as { events: PresentationEvent[] }).events;
  assert.equal(events[0]!.kind, 'plugin/custom');
  assert.deepEqual(events[0]!.payload, { intact: true });
  assert.equal(events[0]!.display?.item, 'unknownFallback', 'S2 unknown extension class');
  assert.equal(events[1]!.kind, 'tool_call');
  assert.deepEqual(events[1]!.payload, { name: 'bash', callId: 'call_child_1', arguments: '{"command":"ls"}' });
  assert.equal(events[2]!.kind, 'tool_result');
  // No presenter in the child transcript: the durable result identity and
  // failure facts are normalized to top-level keys so the Rust execution
  // model can pair the result with its exact callId. No tool card is guessed.
  assert.deepEqual(events[2]!.payload, {
    callId: 'call_child_1',
    isError: false,
    rawContent: [{ type: 'text', text: 'AGENTS.md' }],
    turn: 1,
    step: 1,
  });
  assert.deepEqual(JSON.parse(JSON.stringify(events[3]?.payload)).view?.patchPlan, [{kind: 'delete', path: 'old'}]);
  assert.equal(released, 1);
});

test('R6 0.1.7-rc.2 unknown-mode catalog children reach the pane as unsupported diagnostics, never dropped', async () => {
  const pushed: PresentationEvent[] = [];
  const bridge = new WorkSurfaceBridge({
    sessionId: 'parent', generation: 6, agent,
    subagents: {
      // 0.1.7-rc.2 parent catalogs can record a child whose mode is 'unknown'
      // (SubagentCatalogEntry / SubagentAddress gain the arm). On the seam the
      // bridge consumes — `listDescendants` — the HOST resolves such an entry
      // into `{ kind: 'diagnostic', reason: 'unsupported' }` before the plugin
      // sees it (installed dsh-subagent lib/index.js: `if (entry.mode ===
      // "unknown") result.push({kind:"diagnostic", ... reason:"unsupported"})`),
      // so child rows on this seam are 'one-shot' | 'continuable' |
      // 'external' only.
      // Pin the forwarding contract: the diagnostic row must reach the pane
      // verbatim and must never be actionable as a child.
      listDescendants: async () => [
        { kind: 'child', id: 'child', mode: 'continuable', label: '研究', activity: 'running', hasChildren: false, parentId: 'parent', depth: 1 },
        { kind: 'diagnostic', id: 'child-unknown', parentId: 'parent', depth: 1, reason: 'unsupported' },
      ],
      interrupt: () => undefined,
    },
    projector: () => new PresentationProjector(),
    push: (event) => pushed.push(event), live: () => true,
  });
  await bridge.start();
  const snapshot = pushed[0]!.payload as { subagents: Array<Record<string, unknown>> };
  assert.deepEqual(snapshot.subagents, [
    { kind: 'child', id: 'child', parentId: 'parent', depth: 1, activity: 'running', hasChildren: false, mode: 'continuable', label: '研究' },
    { kind: 'diagnostic', id: 'child-unknown', parentId: 'parent', depth: 1, reason: 'unsupported' },
  ]);
  bridge.interrupt('child-unknown');
  assert.ok(
    pushed.some((event) => event.kind === 'work_surface_error'),
    'an unknown-mode child is a diagnostic, never an interruptible child row',
  );
  bridge.dispose();
});

test('R6 external subagent opens only its official settlement notice from the parent', async () => {
  const pushed: PresentationEvent[] = [];
  const observed: string[] = [];
  const bridge = new WorkSurfaceBridge({
    sessionId: 'parent', generation: 7, agent,
    subagents: {
      listDescendants: async () => [
        { kind: 'child', id: 'external-child', mode: 'external', label: 'sdk run', activity: 'running', hasChildren: false, parentId: 'parent', depth: 1 },
      ],
      interrupt: () => { throw new Error('external must not be interrupted'); },
    },
    sessionQuery: {
      readSession: async () => ({ events: [] }),
      observeSession: async (id) => {
        observed.push(id);
        return {
          header: { id }, inheritedEventCount: 1,
          events: [
            { seq: 0, time: 0, type: 'user/message', data: {
              content: [{ type: 'text', text: 'inherited receipt' }],
              source: { kind: 'subagent-settled', senderSessionId: 'external-child', stopReason: 'completed' },
            } },
            { seq: 1, time: 1, type: 'user/message', data: { content: [{ type: 'text', text: 'unrelated' }], source: { kind: 'user' } } },
            { seq: 2, time: 2, type: 'user/message', data: {
              content: [{ type: 'text', text: 'External receipt marker' }],
              source: { kind: 'subagent-settled', senderSessionId: 'external-child', stopReason: 'aborted', form: 'notice', summary: 'Stopped' },
            } },
          ] as never,
          [Symbol.dispose]: () => undefined,
        };
      },
    },
    projector: () => new PresentationProjector(),
    push: (event) => pushed.push(event), live: () => true,
  });
  await bridge.start();
  const snapshot = pushed[0]!.payload as { subagents: Array<Record<string, unknown>> };
  assert.deepEqual(snapshot.subagents, [
    { kind: 'child', id: 'external-child', parentId: 'parent', depth: 1, activity: 'running', hasChildren: false, mode: 'external', label: 'sdk run' },
  ]);
  bridge.interrupt('external-child');
  await bridge.openTranscript('external-child');
  assert.deepEqual(observed, ['parent']);
  const cut = pushed.find(event => event.kind === 'subagent_transcript')!;
  assert.match(JSON.stringify(cut.payload), /External receipt marker/);
  assert.match(JSON.stringify(cut.payload), /aborted/);
  assert.doesNotMatch(JSON.stringify(cut.payload), /unrelated|inherited receipt/);
  const errors = pushed.filter((event) => event.kind === 'work_surface_error');
  assert.deepEqual(
    errors.map((event) => (event.payload as { operation: string }).operation),
    ['interrupt'],
  );
  bridge.dispose();
});

test('R6 stale actions fail closed and remain non-durable', async () => {
  const pushed: PresentationEvent[] = [];
  const bridge = new WorkSurfaceBridge({
    sessionId: 'parent', generation: 1, agent,
    projector: () => new PresentationProjector(),
    push: (event) => pushed.push(event), live: () => true,
  });
  await bridge.start();
  bridge.kill('foreign');
  bridge.interrupt('foreign');
  await bridge.openTranscript('foreign');
  const errors = pushed.filter((event) => event.kind === 'work_surface_error');
  assert.equal(errors.length, 3);
  assert.ok(errors.every((event) => event.control === true && event.seq === 0xffffffff));
});

function runInfo(id: string, runId: string) {
  return { id: SessionId(id), parentSessionId: SessionId('parent'), runId: SubagentRunId(runId), provider: 'spawn', local: true };
}

test('R6 subagent/end lifecycle edge re-enumerates descendants without a job change', async t => {
  const pushed: PresentationEvent[] = [];
  const root = new Context();
  t.after(() => root.fiber.dispose());
  let descendants: Array<Record<string, unknown>> = [];
  let listCalls = 0;
  const bridge = new WorkSurfaceBridge({
    sessionId: 'parent', generation: 3, agent,
    subagents: {
      listDescendants: async () => {
        listCalls += 1;
        return descendants as never;
      },
      interrupt: () => undefined,
    },
    projector: () => new PresentationProjector(),
    push: (event) => pushed.push(event), live: () => true,
  });
  await bridge.start();
  const unsubscribe = subscribeMemberRuns(root, edge => bridge.noteEdge(edge));
  // initial snapshot: no descendants yet.
  assert.equal(listCalls, 1);
  assert.deepEqual(pushed[0]?.payload && (pushed[0]!.payload as { subagents: unknown[] }).subagents, []);
  // DSH emits 'subagent/end' for the child; bridge must re-enumerate and emit a
  // fresh snapshot containing the child row without any job change.
  descendants = [{ kind: 'child', id: 'child', mode: 'one-shot', label: 'check', activity: 'inactive', hasChildren: false, parentId: 'parent', depth: 1 }];
  root.emit('subagent/end', { ...runInfo('child', 'a'), stopReason: 'completed' });
  await new Promise((resolve) => setImmediate(resolve));
  assert.equal(listCalls, 2, 'a subagent lifecycle edge re-enumerates descendants');
  const last = pushed[pushed.length - 1]!;
  assert.equal(last.kind, 'work_surface_snapshot');
  assert.deepEqual((last.payload as { subagents: unknown[] }).subagents, [
    { kind: 'child', id: 'child', parentId: 'parent', depth: 1, activity: 'inactive', hasChildren: false, mode: 'one-shot', label: 'check',
      provider: 'spawn', residency: 'exited', result: { stopReason: 'completed', hasOutput: false } },
  ]);
  unsubscribe();
  root.emit('subagent/start', runInfo('child', 'b'));
  root.emit('subagent/end', { ...runInfo('child', 'b'), stopReason: 'aborted' });
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(listCalls, 2, 'disposing the root subscription balances both listeners');
  bridge.dispose();
});

test('R6 interrupt passes the official SubagentInterruptAuthority (ancestor agent)', async () => {
  const pushed: PresentationEvent[] = [];
  const calls: Array<{ id: unknown; authority: unknown }> = [];
  const child = { session: { id: 'child' }, status: 'running' } as never;
  const bridge = new WorkSurfaceBridge({
    sessionId: 'parent', generation: 5, agent,
    agents: { get: id => id === 'parent' ? agent : child },
    subagents: {
      rootOf: () => agent,
      listDescendants: async () => [
        { kind: 'child', id: 'child', mode: 'continuable', label: '研究', activity: 'running', hasChildren: false, parentId: 'parent', depth: 1 },
      ],
      interrupt: (id, authority) => { calls.push({ id, authority }); },
    },
    projector: () => new PresentationProjector(),
    push: (event) => pushed.push(event), live: () => true,
  });
  await bridge.start();
  bridge.interrupt('child');
  assert.equal(calls.length, 1, 'interrupt reaches the official seam exactly once');
  assert.deepEqual(
    calls[0]!.authority,
    { kind: 'ancestor', agent },
    'interrupt admission requires a SubagentInterruptAuthority (shape unchanged since 0.1.2-rc.1); a bare Agent would throw UNAUTHORIZED on the real host',
  );
  assert.deepEqual(
    pushed.filter((event) => event.kind === 'work_surface_error'),
    [],
    'a legal interrupt must not surface an error row',
  );
  bridge.dispose();
});

test('R6 jobs event subscription is session-scoped at start and bumps monotonic revisions', async () => {
  const pushed: PresentationEvent[] = [];
  let listeners: Array<(event: unknown) => void> = [];
  const filters: unknown[] = [];
  const snapshot = {
    id: 'j1', kind: 'bash', label: 'sleep 1', status: 'running',
    startedAt: 1,
    output: { total: 0, earliest: 0 },
  };
  const jobs = {
    list: () => [snapshot],
    get: () => { throw new Error('consuming read must never be called'); },
    kill: () => 'requested' as const,
    // 0.1.7-rc.2: lifecycle/output changes arrive through
    // `events.subscribe(filter, listener)`; the registry delivers exactly the
    // filtered set, so the bridge subscribes once with this session's owner
    // scope and refreshes on every delivered event.
    events: {
      subscribe: (filter: unknown, listener: (event: unknown) => void) => {
        filters.push(filter);
        listeners.push(listener);
        return () => { listeners = listeners.filter((l) => l !== listener); };
      },
    },
    attachController: () => () => undefined,
  } as never;
  const bridge = new WorkSurfaceBridge({
    sessionId: 'parent', generation: 1, agent, jobs,
    projector: () => new PresentationProjector(),
    push: (event) => pushed.push(event), live: () => true,
  });
  await bridge.start();
  assert.equal(listeners.length, 1, 'jobs event subscription registered at start');
  assert.deepEqual(filters, [{ owner: SessionId('parent') }], 'subscription filter is this session (owned + unowned jobs)');
  assert.equal((pushed[0]!.payload as { revision: number }).revision, 1);

  const tick = () => new Promise((resolve) => setImmediate(resolve));
  listeners[0]!({ type: 'progress', job: snapshot });
  await tick();
  listeners[0]!({ type: 'settled', job: { ...snapshot, status: 'completed', finishedAt: 2 }, cause: 'producer', awaited: false });
  await tick();
  listeners[0]!({ type: 'output', id: 'j1', owner: SessionId('parent'), total: 12 });
  await tick();
  assert.deepEqual(
    pushed.map((event) => (event.payload as { revision: number }).revision),
    [1, 2, 3],
    'status/registration events re-emit with a strictly monotonic revision; an output pulse feeds C5 only and must not snapshot',
  );
  assert.equal(
    (pushed[2]!.payload as { initial: boolean }).initial,
    false,
    'post-start refreshes are live snapshots, never initial',
  );
  bridge.dispose();
  assert.equal(listeners.length, 0, 'dispose releases the jobs event listener');
});

test('R6 stale generation (live()=false) suppresses snapshots, actions, and error rows', async () => {
  const pushed: PresentationEvent[] = [];
  const bridge = new WorkSurfaceBridge({
    sessionId: 'parent', generation: 1, agent,
    jobs: {
      list: () => [],
      get: () => { throw new Error('consuming read must never be called'); },
      kill: () => 'requested' as const,
      events: { subscribe: () => () => undefined },
      attachController: () => () => undefined,
    } as never,
    projector: () => new PresentationProjector(),
    push: (event) => pushed.push(event), live: () => false,
  });
  await bridge.start();
  bridge.kill('j1');
  bridge.interrupt('child');
  await bridge.openTranscript('child');
  assert.deepEqual(
    pushed,
    [],
    'no snapshot and no error control may be emitted for a stale generation',
  );
});

test('R6 subagent/start and subagent/end edges each re-enumerate so mid-session children are visible', async () => {
  const pushed: PresentationEvent[] = [];
  let descendants: Array<Record<string, unknown>> = [];
  let listCalls = 0;
  const bridge = new WorkSurfaceBridge({
    sessionId: 'parent', generation: 3, agent,
    subagents: {
      listDescendants: async () => {
        listCalls += 1;
        return descendants as never;
      },
      interrupt: () => undefined,
    },
    projector: () => new PresentationProjector(),
    push: (event) => pushed.push(event), live: () => true,
  });
  await bridge.start();
  assert.equal(listCalls, 1);
  const tick = () => new Promise((resolve) => setImmediate(resolve));
  // DSH 'subagent/start' fires the moment the child is delegated; the bridge
  // must surface it as running immediately, not only after it ends.
  descendants = [{ kind: 'child', id: 'child', mode: 'one-shot', label: 'check', activity: 'running', hasChildren: false, parentId: 'parent', depth: 1 }];
  bridge.noteEdge(runInfo('child', 'a'));
  await tick();
  assert.equal(listCalls, 2, 'a subagent/start edge re-enumerates descendants');
  const started = pushed[pushed.length - 1]!;
  assert.equal((started.payload as { subagents: Array<{ activity: string }> }).subagents[0]!.activity, 'running');
  // DSH 'subagent/end' refreshes the same child to its settled activity.
  descendants = [{ kind: 'child', id: 'child', mode: 'one-shot', label: 'check', activity: 'inactive', hasChildren: false, parentId: 'parent', depth: 1 }];
  bridge.noteEdge({ ...runInfo('child', 'a'), stopReason: 'completed' });
  await tick();
  assert.equal(listCalls, 3, 'a subagent/end edge re-enumerates descendants');
  const ended = pushed[pushed.length - 1]!;
  assert.equal((ended.payload as { subagents: Array<{ activity: string }> }).subagents[0]!.activity, 'inactive');
  bridge.dispose();
});


function transcriptHarness() {
  const listeners = new Map<string, Array<(...args: never[]) => void>>();
  const makeChild = (id: string) => {
    const session = { id: SessionId(id), snapshotEvents: () => [] };
    return {
      session,
      agent: {
        id,
        session,
        ctx: {
          get: () => undefined,
          on: (name: string, listener: (...args: never[]) => void) => {
            const list = listeners.get(name) ?? [];
            list.push(listener);
            listeners.set(name, list);
            return () => {
              listeners.set(name, (listeners.get(name) ?? []).filter((entry) => entry !== listener));
            };
          },
        },
      } as never,
    };
  };
  const fire = (session: unknown, event: unknown) => {
    for (const listener of listeners.get('session/event') ?? []) {
      (listener as (session: unknown, event: unknown) => void)(session, event);
    }
  };
  return { listeners, makeChild, fire };
}

test('R6 child transcript subscribes to the child session and streams durable appends', async () => {
  const pushed: PresentationEvent[] = [];
  const { listeners, makeChild, fire } = transcriptHarness();
  const child = makeChild('child');
  let released = 0;
  let descendants: Array<Record<string, unknown>> = [{
    kind: 'child', id: 'child', parentId: 'parent', depth: 1,
    activity: 'running', hasChildren: false, mode: 'continuable', label: 'scout',
  }];
  const bridge = new WorkSurfaceBridge({
    sessionId: 'parent', generation: 2, agent,
    agents: { get: (id: never) => (String(id) === 'child' ? child.agent : undefined) },
    subagents: {
      rootOf: () => agent,
      listDescendants: async () => descendants as never,
      interrupt: () => undefined,
    },
    sessionQuery: {
      readSession: async () => ({ events: [] }),
      observeSession: async () => ({
        header: { id: 'child' },
        cursor: 1,
        events: [
          { seq: 0, time: 1, type: 'user/message', data: { id: 'u1', role: 'user', content: [{ type: 'text', text: 'go' }], source: { kind: 'user' } } },
          { seq: 1, time: 2, type: 'tool/call', data: { turn: 1, step: 1, callId: 'c1', name: 'bash', arguments: '{}' } },
        ] as never,
        [Symbol.dispose]: () => { released += 1; },
      }),
    },
    projector: () => new PresentationProjector(),
    push: (event) => pushed.push(event),
    live: () => true,
  });
  await bridge.start();
  await bridge.openTranscript('child');
  assert.ok(listeners.get('session/event')?.length, 'the child session is watched before the cut resolves');
  const initial = pushed.find((event) => event.kind === 'subagent_transcript')!;
  const initialEvents = (initial.payload as unknown as { events: PresentationEvent[] }).events;
  assert.deepEqual(initialEvents.map((event) => event.kind), ['user_message', 'tool_call']);
  assert.equal(released, 1, 'the immutable observation lease is released after the cut');

  // One durable result appended on the child's own session reaches the open
  // transcript through the same product fold (tool result pairs by callId).
  fire(child.session, {
    seq: 2, time: 3, type: 'tool/result',
    data: { turn: 1, step: 1, message: { id: 'm1', role: 'tool', source: { kind: 'tool', callId: 'c1' }, toolCallId: 'c1', isError: false, content: [{ type: 'text', text: 'ok' }] } },
  });
  const firstUpdate = pushed.filter((event) => event.kind === 'subagent_transcript_update').at(-1)!;
  assert.equal((firstUpdate.payload as { childSessionId: string }).childSessionId, 'child');
  const updateEvents = (firstUpdate.payload as unknown as { events: PresentationEvent[] }).events;
  assert.deepEqual(updateEvents.map((event) => event.kind), ['tool_result']);

  const beforeDuplicate = pushed.length;
  fire(child.session, {
    seq: 2, time: 3, type: 'tool/result',
    data: { turn: 1, step: 1, message: { id: 'm1', role: 'tool', source: { kind: 'tool', callId: 'c1' }, toolCallId: 'c1', isError: false, content: [{ type: 'text', text: 'ok' }] } },
  });
  assert.equal(pushed.length, beforeDuplicate, 'a duplicate durable seq is not re-projected');
  fire({ id: SessionId('other') }, {
    seq: 3, time: 4, type: 'assistant/message',
    data: { turn: 1, step: 1, message: { id: 'm2', role: 'assistant', content: [{ type: 'text', text: 'foreign' }], source: { kind: 'model', provider: 'x', model: 'y' } }, stream: [] },
  });
  assert.equal(pushed.length, beforeDuplicate, 'a foreign session never appends to this transcript');

  // The authoritative catalog says the child settled: the top bar follows
  // without a close/reopen, and the append is activity-only.
  descendants = descendants.map((row) => ({ ...row, activity: 'inactive' }));
  await bridge.refresh(false);
  const settled = pushed.filter((event) => event.kind === 'subagent_transcript_update').at(-1)!;
  assert.equal((settled.payload as { activity: string }).activity, 'inactive');
  assert.deepEqual((settled.payload as unknown as { events: PresentationEvent[] }).events, []);

  const beforeClose = pushed.length;
  bridge.closeTranscript('child');
  fire(child.session, {
    seq: 4, time: 5, type: 'assistant/message',
    data: { turn: 1, step: 1, message: { id: 'm3', role: 'assistant', content: [{ type: 'text', text: 'after close' }], source: { kind: 'model', provider: 'x', model: 'y' } }, stream: [] },
  });
  assert.equal(pushed.length, beforeClose, 'no append after the surface closes');
  bridge.dispose();
});

test('R6 child transcript buffers events across the snapshot await and drops the overlap', async () => {
  const pushed: PresentationEvent[] = [];
  const { makeChild, fire } = transcriptHarness();
  const child = makeChild('child');
  let resolveObservation!: (value: unknown) => void;
  const observation = new Promise((resolve) => { resolveObservation = resolve; });
  const bridge = new WorkSurfaceBridge({
    sessionId: 'parent', generation: 1, agent,
    agents: { get: (id: never) => (String(id) === 'child' ? child.agent : undefined) },
    subagents: {
      rootOf: () => agent,
      listDescendants: async () => [{
        kind: 'child', id: 'child', parentId: 'parent', depth: 1,
        activity: 'running', hasChildren: false, mode: 'continuable', label: 'scout',
      }] as never,
      interrupt: () => undefined,
    },
    sessionQuery: {
      readSession: async () => ({ events: [] }),
      observeSession: () => observation as never,
    },
    projector: () => new PresentationProjector(),
    push: (event) => pushed.push(event),
    live: () => true,
  });
  await bridge.start();
  const opening = bridge.openTranscript('child');
  // The listener is attached before the lease resolves. seq 1 is already in
  // the cut, seq 2 is genuinely new: the overlap must not double-apply, the
  // new event must not be lost.
  fire(child.session, { seq: 1, time: 2, type: 'tool/call', data: { turn: 1, step: 1, callId: 'c1', name: 'bash', arguments: '{}' } });
  fire(child.session, { seq: 2, time: 3, type: 'assistant/message', data: { turn: 1, step: 1, message: { id: 'm1', role: 'assistant', content: [{ type: 'text', text: 'late' }], source: { kind: 'model', provider: 'x', model: 'y' } }, stream: [] } });
  resolveObservation({
    header: { id: 'child' },
    cursor: 1,
    events: [{ seq: 1, time: 2, type: 'tool/call', data: { turn: 1, step: 1, callId: 'c1', name: 'bash', arguments: '{}' } }] as never,
    [Symbol.dispose]: () => undefined,
  });
  await opening;
  const initial = pushed.find((event) => event.kind === 'subagent_transcript')!;
  assert.equal((initial.payload as unknown as { events: PresentationEvent[] }).events.length, 1);
  const updates = pushed.filter((event) => event.kind === 'subagent_transcript_update');
  assert.equal(updates.length, 1, 'only the genuinely new buffered event is appended');
  assert.equal((updates[0]!.payload as unknown as { events: PresentationEvent[] }).events[0]!.kind, 'assistant_message');
  bridge.dispose();
});

test('R6 opening another child releases the previous transcript subscription', async () => {
  const pushed: PresentationEvent[] = [];
  const { listeners, makeChild, fire } = transcriptHarness();
  const first = makeChild('child-a');
  const second = makeChild('child-b');
  const children = new Map([['child-a', first], ['child-b', second]]);
  const descendants: Array<Record<string, unknown>> = [
    { kind: 'child', id: 'child-a', parentId: 'parent', depth: 1, activity: 'running', hasChildren: false, mode: 'continuable', label: 'a' },
    { kind: 'child', id: 'child-b', parentId: 'parent', depth: 1, activity: 'running', hasChildren: false, mode: 'continuable', label: 'b' },
  ];
  const bridge = new WorkSurfaceBridge({
    sessionId: 'parent', generation: 1, agent,
    agents: { get: (id: never) => children.get(String(id))?.agent },
    subagents: {
      rootOf: () => agent,
      listDescendants: async () => descendants as never,
      interrupt: () => undefined,
    },
    sessionQuery: {
      readSession: async () => ({ events: [] }),
      observeSession: async (id: never) => ({
        header: { id: String(id) },
        cursor: -1,
        events: [] as never,
        [Symbol.dispose]: () => undefined,
      }),
    },
    projector: () => new PresentationProjector(),
    push: (event) => pushed.push(event),
    live: () => true,
  });
  await bridge.start();
  await bridge.openTranscript('child-a');
  await bridge.openTranscript('child-b');

  const before = pushed.length;
  fire(first.session, {
    seq: 0, time: 1, type: 'assistant/message',
    data: { turn: 1, step: 1, message: { id: 'a1', role: 'assistant', content: [{ type: 'text', text: 'from a' }], source: { kind: 'model', provider: 'x', model: 'y' } }, stream: [] },
  });
  assert.equal(pushed.length, before, 'the closed child never appends');
  fire(second.session, {
    seq: 0, time: 1, type: 'assistant/message',
    data: { turn: 1, step: 1, message: { id: 'b1', role: 'assistant', content: [{ type: 'text', text: 'from b' }], source: { kind: 'model', provider: 'x', model: 'y' } }, stream: [] },
  });
  const update = pushed.filter((event) => event.kind === 'subagent_transcript_update').at(-1)!;
  assert.equal((update.payload as { childSessionId: string }).childSessionId, 'child-b');
  // A close for a different child is a no-op: the open child keeps appending.
  bridge.closeTranscript('child-a');
  fire(second.session, {
    seq: 1, time: 2, type: 'assistant/message',
    data: { turn: 1, step: 1, message: { id: 'b2', role: 'assistant', content: [{ type: 'text', text: 'still open' }], source: { kind: 'model', provider: 'x', model: 'y' } }, stream: [] },
  });
  const stillOpen = pushed.filter((event) => event.kind === 'subagent_transcript_update').at(-1)!;
  assert.equal((stillOpen.payload as { childSessionId: string }).childSessionId, 'child-b');
  bridge.dispose();
});

test('R6 closing a running transcript releases the child stream before it settles', async () => {
  const pushed: PresentationEvent[] = [];
  const { makeChild, fire } = transcriptHarness();
  const child = makeChild('child');
  const bridge = new WorkSurfaceBridge({
    sessionId: 'parent', generation: 1, agent,
    agents: { get: (id: never) => (String(id) === 'child' ? child.agent : undefined) },
    subagents: {
      rootOf: () => agent,
      listDescendants: async () => [{
        kind: 'child', id: 'child', parentId: 'parent', depth: 1,
        activity: 'running', hasChildren: false, mode: 'continuable', label: 'scout',
      }] as never,
      interrupt: () => undefined,
    },
    sessionQuery: {
      readSession: async () => ({ events: [] }),
      observeSession: async () => ({
        header: { id: 'child' },
        cursor: -1,
        events: [] as never,
        [Symbol.dispose]: () => undefined,
      }),
    },
    projector: () => new PresentationProjector(),
    push: (event) => pushed.push(event),
    live: () => true,
  });
  await bridge.start();
  await bridge.openTranscript('child');
  fire(child.session, {
    seq: 0, time: 1, type: 'tool/call',
    data: { turn: 1, step: 1, callId: 'c1', name: 'bash', arguments: '{}' },
  });
  assert.equal(pushed.filter((event) => event.kind === 'subagent_transcript_update').length, 1);
  // Close while the child is still running: this is the release path Esc uses.
  bridge.closeTranscript('child');
  const before = pushed.length;
  fire(child.session, {
    seq: 1, time: 2, type: 'assistant/message',
    data: { turn: 1, step: 1, message: { id: 'm1', role: 'assistant', content: [{ type: 'text', text: 'after close' }], source: { kind: 'model', provider: 'x', model: 'y' } }, stream: [] },
  });
  assert.equal(pushed.length, before, 'a closed running child never appends');
  bridge.closeTranscript('child'); // idempotent
  bridge.dispose();
});

test('Team transcripts adopt the member project theme and follow only its live session overrides', async () => {
  const dir = mkdtempSync(join(tmpdir(), 'dsh-member-theme-'));
  const memberDir = join(dir, 'member');
  mkdirSync(memberDir);
  const file = workspaceSettingsPath(memberDir);
  const pushed: PresentationEvent[] = [];
  const profile = { get: () => ({ theme: 'gruvbox' }), update: async () => undefined };
  const root = new ConfigStore(profile, () => dir);
  const { makeChild, fire } = transcriptHarness();
  const child = makeChild('child');
  const moved = (seq: number, cwd: string) => ({ seq, time: seq, type: 'working-directory/change', data: { cwd } });
  let initialCut = true;
  let missingProjection = false;
  let bufferOnOpen = false;
  let member: ConfigStore | undefined;
  const bridge = new WorkSurfaceBridge({
    sessionId: 'parent', generation: 9, agent,
    agents: { get: id => id === 'child' ? child.agent : agent },
    subagents: {
      rootOf: () => agent,
      listDescendants: async () => [{
        kind: 'child', id: 'child', parentId: 'parent', mode: 'continuable',
        activity: 'inactive', hasChildren: false, depth: 1,
      }],
      interrupt: () => undefined,
      prompt: async () => ({ messageId: 'fixture' }),
    },
    sessionQuery: {
      observeSession: async () => {
        const projectedCwd = bufferOnOpen ? dir : memberDir;
        if (bufferOnOpen) {
          fire(child.session, moved(5, memberDir));
          fire(child.session, moved(4, dir));
          fire(child.session, moved(3, dir));
          bufferOnOpen = false;
        }
        return {
          header: { id: 'child', cwd: dir, parentSession: 'parent' }, cursor: 3, inheritedEventCount: 0,
          events: [{ seq: 0, time: 1, type: 'subagent/descriptor',
            data: { version: 3, provider: 'spawn', mode: 'continuable', label: 'member' } },
            ...(initialCut ? [] : [moved(1, dir), moved(3, memberDir)])] as never,
          projections: missingProjection ? undefined : initialCut ? projectionRead({ workingDirectory: projectedCwd }, 3) : {
            ...projectionRead({ workingDirectory: dir }, 3),
            meta: { workingDirectory: { registered: true, seq: 1, error: true } },
          },
          [Symbol.dispose]() {},
        };
      },
      readSession: async () => ({ events: [] }),
    },
    observeMemberTheme: (id, cwd) => {
      assert.equal(id, 'child');
      assert.equal(cwd, memberDir);
      return root.observeSessionTheme(cwd, () => member?.current?.theme);
    },
    projector: () => new PresentationProjector(),
    push: (event) => pushed.push(event), live: () => true,
  });
  const latestTheme = () => {
    const event = pushed.filter(({ kind }) => kind === 'subagent_transcript' || kind === 'subagent_transcript_update').at(-1);
    const payload = event?.payload;
    assert.ok(payload && typeof payload === 'object' && !Array.isArray(payload));
    return payload.theme;
  };
  try {
    await updateWorkspaceSection(workspaceSettingsPath(dir), () => ({ theme: 'solarized' }));
    await updateWorkspaceSection(file, () => ({ theme: 'nord' }));
    root.adoptLatest();
    await bridge.start();
    await bridge.openTranscript('child');
    assert.equal(latestTheme(), 'nord');

    await updateWorkspaceSection(file, () => ({ theme: 'default-dark' }));
    fire(child.session, moved(4, dir));
    await bridge.refresh(false);
    assert.equal(latestTheme(), 'nord', 'an open transcript keeps its adopted theme after an external write or cd');

    member = new ConfigStore(profile, () => memberDir);
    member.adoptLatest();
    member.applyScalarSettings({ theme: 'terminal' }, 'session');
    await bridge.refresh(false);
    assert.equal(latestTheme(), 'terminal');
    bridge.closeTranscript('child');
    await bridge.openTranscript('child');
    assert.equal(latestTheme(), 'terminal');

    member = undefined;
    initialCut = false;
    bridge.closeTranscript('child');
    await bridge.openTranscript('child');
    assert.equal(latestTheme(), 'default-dark');

    missingProjection = true;
    bridge.closeTranscript('child');
    await bridge.openTranscript('child');
    assert.equal(latestTheme(), 'default-dark');

    await updateWorkspaceSection(file, () => ({ theme: 'tokyo-night' }));
    missingProjection = false;
    initialCut = true;
    bufferOnOpen = true;
    bridge.closeTranscript('child');
    await bridge.openTranscript('child');
    assert.equal(latestTheme(), 'tokyo-night', 'an older buffered cwd cannot override the newest opening scope');
    assert.equal(root.current?.theme, 'solarized');
  } finally {
    bridge.dispose();
    rmSync(dir, { recursive: true, force: true });
  }
});

test('Team capacity follows the root pool and an old end cannot retire a restarted member', async () => {
  const pushed: PresentationEvent[] = [];
  let running = 2;
  const memberRuns = new MemberRuns();
  const host = {
    rootOf: () => agent,
    capacityOf: () => ({ running, limit: 8 }),
    listDescendants: async () => Array.from({ length: 12 }, (_, i) => ({
      kind: 'child' as const, id: String(i), activity: 'inactive' as const,
      hasChildren: false, mode: 'continuable' as const, parentId: 'parent', depth: 1,
    })),
    interrupt: () => undefined,
  };
  const bridge = new WorkSurfaceBridge({
    sessionId: 'parent', generation: 1, agent, memberRuns, subagents: host,
    projector: () => new PresentationProjector(), push: event => pushed.push(event), live: () => true,
  });
  await bridge.start();
  const latest = () => JSON.parse(JSON.stringify(pushed.at(-1)?.payload));
  assert.deepEqual(latest().team.capacity, { running: 2, limit: 8 });
  assert.equal(latest().subagents[0].residency, undefined);
  for (let i = 0; i < 12; i++) {
    bridge.noteEdge(runInfo(String(i), 'a'));
    if (i >= 2) bridge.noteEdge({ ...runInfo(String(i), 'a'), stopReason: 'completed' });
  }
  bridge.noteEdge(runInfo('0', 'b'));
  bridge.noteEdge({ ...runInfo('0', 'a'), stopReason: 'error' });
  await new Promise(resolve => setImmediate(resolve));
  assert.deepEqual(latest().subagents.map((m: { residency: string }) => m.residency),
    ['resident', 'resident', ...Array(10).fill('exited')]);
  running = 9;
  await bridge.refresh();
  assert.deepEqual(latest().team.capacity, { running: 9, limit: 8 });
  bridge.dispose();
  memberRuns.record({ ...runInfo('0', 'b'), stopReason: 'completed' });
  const resumed = new WorkSurfaceBridge({
    sessionId: 'parent', generation: 3, agent, memberRuns, subagents: host,
    projector: () => new PresentationProjector(), push: event => pushed.push(event), live: () => true,
  });
  await resumed.start();
  assert.equal(latest().subagents[11].residency, 'exited');
  assert.equal(latest().subagents[0].residency, 'exited');
  resumed.dispose();
});

function jobHarness() {
  const pushed: PresentationEvent[] = [];
  const killed: unknown[][] = [];
  const reads: unknown[][] = [];
  const owner = SessionId('parent');
  const job = (id: string, fields: Record<string, unknown> = {}) => ({
    id, owner, kind: 'bash', label: 'npm test', description: '跑集成测试', status: 'running',
    startedAt: 100, output: { total: 0, earliest: 0 }, ...fields,
  });
  let rows: ReturnType<typeof job>[] = [];
  let emit!: (event: unknown) => void;
  const registry = {
    events: { subscribe: (_: unknown, fn: typeof emit) => { emit = fn; return () => {}; } },
    attachController: () => () => {},
    list: () => rows,
    get: (id: string) => {
      const found = rows.find(row => row.id === id);
      if (!found) throw new Error('unknown job');
      return found;
    },
    kill: (...args: unknown[]) => { killed.push(args); return 'requested'; },
    readAt: (...args: unknown[]) => {
      reads.push(args);
      return { chunks: [], next: 0, lossy: false };
    },
  };
  const create = (extra: Partial<ConstructorParameters<typeof WorkSurfaceBridge>[0]> = {}) =>
    new WorkSurfaceBridge({
      sessionId: owner, generation: 4, agent, jobs: registry as never,
      projector: () => new PresentationProjector(), push: event => pushed.push(event),
      live: () => true, jobOutputThrottleMs: () => 1000, ...extra,
    });
  const snapshots = () => pushed.filter(e => e.kind === 'work_surface_snapshot')
    .map(e => (e.payload as { jobs: Record<string, unknown>[] }).jobs);
  return {
    create, job, killed, reads, pushed, snapshots, owner, registry,
    latest: () => snapshots().at(-1)!,
    set: (...items: typeof rows) => { rows = items; },
    emit: (event: unknown) => emit(event),
    lifecycle(type: string, value: ReturnType<typeof job>) {
      rows = rows.filter(row => row.id !== value.id);
      if (type !== 'removed') rows.push(value);
      emit({ type, job: value, cause: 'producer', awaited: true });
    },
  };
}

test('attached short command stays on its tool card through settlement, final pulse and removal', async () => {
  const h = jobHarness();
  const bridge = h.create();
  await bridge.start();
  const fg = h.job('short', { attached: true });
  bridge.ingestSessionEvent({ type: 'job/registered', data: { ...fg, jobId: fg.id } });
  h.lifecycle('registered', fg);
  h.emit({ type: 'output', id: fg.id, owner: h.owner, total: 3 });
  bridge.kill(fg.id);
  const done = { ...fg, status: 'completed', output: { total: 3, earliest: 0 } };
  bridge.ingestSessionEvent({ type: 'job/settled', data: { ...done, jobId: fg.id } });
  h.lifecycle('settled', done);
  h.emit({ type: 'output', id: fg.id, owner: h.owner, total: 3 });
  h.lifecycle('removed', done);
  await bridge.refresh();
  assert.deepEqual(h.snapshots().flat(), []);
  assert.deepEqual(h.reads, []);
  assert.deepEqual(h.killed, []);
  assert.ok(!h.pushed.some(e => e.kind === 'job_output'));
  bridge.dispose();
});

test('one row per owner and id across initial, registered, detached, re-read and PTC dispatch', async () => {
  const h = jobHarness();
  const bg = h.job('direct');
  const fg = h.job('timeout', { attached: true });
  const ptc = h.job('nested');
  const registered = (id: string, callId: string, rootCallId = callId) => ({
    type: 'job/registered', data: { ...h.job(id), jobId: id, toolCall: { callId, rootCallId } },
  });
  h.set(bg, fg);
  const bridge = h.create({ initialSessionEvents: [registered(bg.id, 'c'), registered(fg.id, 'w')] });
  await bridge.start();
  h.lifecycle('registered', bg);
  h.lifecycle('progress', fg);
  assert.deepEqual(h.latest().map(j => j.id), [bg.id]);
  h.lifecycle('detached', h.job(fg.id));
  bridge.ingestSessionEvent(registered(ptc.id, 's', 'root'));
  h.lifecycle('registered', ptc);
  bridge.ingestSessionEvent({ type: 'tool/ptc-dispatch', data: { subCallId: 's', rootCallId: 'root' } });
  h.set(bg, bg, h.job(fg.id), ptc);
  await bridge.refresh();
  assert.deepEqual(h.latest().map(j => [j.id, j.origin, j.scope]),
    [['direct', 'tool', 'current'], ['timeout', 'tool', 'current'], ['nested', 'ptc', 'current']]);
  assert.ok(h.snapshots().every(rows => new Set(rows.map(row => row.id)).size === rows.length));
  bridge.dispose();
});

test('same label cannot redirect a stop, and a request waits for the actual terminal outcome', async () => {
  const h = jobHarness();
  const a = h.job('first');
  const b = h.job('second');
  h.set(a, b);
  const bridge = h.create();
  await bridge.start();
  bridge.kill(b.id);
  bridge.kill(b.id);
  await bridge.refresh();
  assert.deepEqual(h.killed, [[b.id, h.owner, 'cancelled from dsh-build TUI']]);
  const pending = h.latest().find(row => row.id === b.id)!;
  assert.equal(typeof pending.stopRequestedAt, 'number');
  assert.equal(pending.status, 'running');
  h.lifecycle('stopping', { ...b, status: 'stopping' });
  assert.equal(h.latest().find(row => row.id === b.id)!.stopRequestedAt, pending.stopRequestedAt);
  h.lifecycle('settled', h.job(b.id, { status: 'completed', finishedAt: Date.now(), exitCode: 7 }));
  const done = h.latest().find(row => row.id === b.id)!;
  assert.equal(done.status, 'completed');
  assert.equal(done.exitCode, 7);
  assert.equal(done.description, '跑集成测试');
  assert.ok(!('signal' in done));
  bridge.kill(b.id);
  assert.equal(h.killed.length, 1);
  bridge.dispose();
});

test('a fresh ownership, attachment, id, lifecycle or live agent mismatch fences job controls', async () => {
  for (const override of [
    { owner: undefined }, { owner: 'other' }, { attached: true }, { status: 'stopping' },
    { status: 'completed' }, { id: 'other-id' }, { startedAt: 200 },
  ]) {
    const h = jobHarness();
    h.set(h.job('selected'));
    const bridge = h.create();
    await bridge.start();
    h.registry.get = () => h.job('selected', override);
    bridge.kill('selected');
    assert.deepEqual(h.killed, [], JSON.stringify(override));
    bridge.dispose();
  }
  const h = jobHarness();
  h.set(h.job('selected'));
  const bridge = h.create({ agents: { get: () => ({ id: 'parent' } as never) } });
  await bridge.start();
  bridge.kill('selected');
  assert.deepEqual(h.killed, []);
  bridge.dispose();
});

test('current, previous, copied and unowned jobs keep distinct identities and permissions', async () => {
  const h = jobHarness();
  const initial = (owner: string, jobId: string, seq: number, done = false) => ({
    type: done ? 'job/settled' : 'job/registered', seq,
    data: { owner, jobId, kind: 'bash', label: jobId, startedAt: 1,
      ...(done && { status: 'failed', finishedAt: 5, detail: 'recorded failure' }) },
  });
  h.set(h.job('same'), h.job('shared', { owner: undefined }), h.job('private', { owner: 'foreign' }),
    h.job('old', { status: 'completed', finishedAt: 200 }), h.job('front', { attached: true }));
  const bridge = h.create({
    historyEnd: 9,
    initialSessionEvents: [
      initial('original', 'same', 1), initial('original', 'same', 2, true), initial('original', 'other', 3),
      initial(h.owner, 'same', 4), initial(h.owner, 'expired', 5), initial(h.owner, 'old', 6, true),
      initial(h.owner, 'front', 7), initial(h.owner, 'removed-short-call', 9, true),
    ],
  });
  await bridge.start();
  assert.deepEqual(h.latest().map(j => [j.id, j.scope, j.status]), [
    ['same', 'current', 'running'], ['old', 'record', 'completed'], ['expired', 'record', 'unknown'],
    ['shared', 'unowned', 'running'], ['same', 'copied', 'failed'], ['other', 'copied', 'unknown'],
  ]);
  assert.equal(new Set(h.latest().map(j => j.rowKey)).size, 6);
  assert.equal(h.latest()[4]!.detail, 'recorded failure');
  assert.deepEqual(bridge.ownedJobs().map(j => j.id), ['same', 'old']);
  for (const id of ['expired', 'other', 'private', 'shared', 'old', 'front']) bridge.kill(id);
  for (const id of ['expired', 'other', 'private', 'front']) bridge.follow(id, 'reader-' + id, jobKey(h.owner, id));
  h.emit({ type: 'output', id: 'shared', total: 42 });
  h.emit({ type: 'output', id: 'same', owner: 'foreign', total: 42 });
  h.emit({ type: 'output', id: 'same', total: 42 });
  assert.deepEqual(h.killed, []);
  assert.deepEqual(h.reads, []);
  bridge.kill('same');
  assert.equal(h.killed.length, 1);
  bridge.dispose();
});

test('a slow descendant snapshot cannot resurrect attached or removed jobs over newer events', async () => {
  const h = jobHarness();
  let finish!: () => void;
  const pending = new Promise<never[]>(resolve => { finish = () => resolve([]); });
  h.set(h.job('early'), h.job('waiting', { attached: true }));
  const bridge = h.create({ subagents: { listDescendants: () => pending, interrupt() {} } });
  const starting = bridge.start();
  h.lifecycle('removed', h.job('early'));
  h.lifecycle('detached', h.job('waiting'));
  h.lifecycle('registered', h.job('later'));
  finish();
  await starting;
  assert.deepEqual(h.latest().map(j => j.id), ['waiting', 'later']);
  assert.ok(h.snapshots().every(s => s.every(j => j.id !== 'early')));
  bridge.dispose();
});

test('stop clock survives window rebind, synchronous stopping, late completion and retry rejection', async () => {
  const h = jobHarness();
  const jobStops = new Map<string, number>();
  h.set(h.job('a'), h.job('b'));
  const bridge = h.create({ jobStops });
  await bridge.start();
  h.registry.kill = (...args) => {
    h.killed.push(args);
    h.lifecycle('stopping', h.job('b', { status: 'stopping' }));
    return 'requested';
  };
  bridge.kill('b');
  const pending = h.latest().find(j => j.id === 'b')!;
  assert.equal(typeof pending.stopRequestedAt, 'number');
  assert.equal(pending.status, 'stopping');
  bridge.dispose();
  const rebound = h.create({ jobStops, generation: 5 });
  await rebound.start();
  rebound.kill('b');
  assert.equal(h.killed.length, 1);
  const done = h.job('b', { status: 'failed', detail: 'real failure', finishedAt: Date.now() });
  h.lifecycle('settled', done);
  h.lifecycle('settled', done);
  const final = h.latest().find(j => j.id === 'b')!;
  assert.equal(final.stopRequestedAt, pending.stopRequestedAt);
  assert.equal(final.detail, 'real failure');
  assert.equal(final.scope, 'record');
  assert.ok(!('exitCode' in final) && !('signal' in final));
  assert.equal(h.pushed.filter(e => e.kind === 'job_output').length, 1);
  h.registry.kill = () => { throw new Error('permission changed'); };
  rebound.kill('a');
  assert.ok(!('stopRequestedAt' in h.latest().find(j => j.id === 'a')!));
  h.registry.kill = () => 'already-finished';
  rebound.kill('a');
  assert.ok(!('stopRequestedAt' in h.latest().find(j => j.id === 'a')!));
  rebound.dispose();
  h.set(h.job('a'));
  const later = h.create({ jobStops, generation: 6 });
  await later.start();
  assert.equal(jobStops.size, 0, 'retired while hidden');
  later.dispose();
});

test('jobs remain readable when descendant discovery fails', async () => {
  const h = jobHarness();
  h.set(h.job('independent'));
  const bridge = h.create({
    subagents: { listDescendants: async () => { throw new Error('child catalog unavailable'); }, interrupt() {} },
  });
  await bridge.start();
  assert.deepEqual(h.latest().map(j => j.id), ['independent']);
  assert.ok(h.pushed.some(e => e.kind === 'work_surface_error'));
  bridge.follow('independent', 'read', jobKey(h.owner, 'independent'));
  assert.equal(h.reads.length, 1);
  bridge.dispose();
});

test('job actions require the published instance, pane and generation before reaching the bridge', async () => {
  const h = jobHarness();
  h.set(h.job('selected'));
  const bridge = h.create();
  await bridge.start();
  const window = { sessionId: h.owner, instance: 'instance-1', generation: 4 };
  const entry = { ...window, workSurfaces: bridge, handle: { agent } };
  const state = {
    activeSessionId: h.owner, liveSessions: new Map([[h.owner, entry]]), deliveredWindow: window,
    transitionCoordinator: { generation: 4 }, inputStopped: false, disposed: false,
  };
  const origin = { ...window, pane: 'main' };
  const dispatch = (changes: Record<string, unknown>) => {
    for (const type of ['job-follow', 'job-kill']) {
      handleWorkSurfaceAction({} as never, state as never, {} as never,
        { type, origin, sessionId: h.owner, generation: 4, jobId: 'selected', rowKey: jobKey(h.owner, 'selected'),
          requestId: 'open', ...changes } as never);
    }
  };
  for (const mismatch of [
    { origin: undefined }, { origin: { ...origin, instance: 'expired' } }, { origin: { ...origin, pane: 'side' } },
    { origin: { ...origin, generation: 3 } }, { origin: { ...origin, sessionId: 'foreign' } },
    { generation: 3 }, { sessionId: 'foreign' },
  ]) dispatch(mismatch);
  state.inputStopped = true;
  dispatch({});
  state.inputStopped = false;
  state.transitionCoordinator.generation = 5;
  dispatch({});
  assert.deepEqual([h.killed.length, h.reads.length], [0, 0]);
  state.transitionCoordinator.generation = 4;
  dispatch({});
  assert.deepEqual([h.killed.length, h.reads.length], [1, 1]);
  bridge.dispose();
});
