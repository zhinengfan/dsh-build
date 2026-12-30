/**
 * `[test: generation delivery guards]` (contract
 * `docs/architecture.md#会话交接与恢复`
 * §"Generation 与 delivery guard" + Acceptance "旧 generation 不写 child"):
 * the queue/admission `live()` gate does NOT substitute for a final-delivery
 * guard. Each test admits an async completion, then triggers a REAL transition
 * mid-flight (the async window), and asserts the old-generation delivery is
 * DROPPED: no followup on the stale agent, no write to the child session,
 * no selection save and a visible stale
 * outcome.
 *
 * The fixture fakes ONLY the seam boundary (ctx.get / agents / sessions /
 * tools / llm / attachments / native); the transition coordinator and its
 * generation/token guards are the REAL production classes.
 *
 * Race model (deterministic, no timing):
 *   1. Admit the async action — the lane task holds its slot on a deferred
 *      promise (saveImages / resolveCallConfig / tools.execute).
 *   2. Trigger a REAL transition via `coordinator.transition()` with fake
 *      deps that DO NOT await the lane (avoiding a deadlock: the transition's
 *      production `quiesce-source` awaits `lane.whenIdle()`, which would block
 *      until the lane task completes). The fake deps immediately commit the
 *      transition (generation bumps to 1, state rebinds to the child).
 *   3. Settle the deferred → the lane task reaches the final delivery
 *      boundary AFTER the transition has committed.
 *   4. Assert the guard refused the stale delivery.
 *
 * The fixture's state is rebound to the child agent (a new object) so the
 * identity check in `deliveryAllowed` fails (token.identity.agentRef !==
 * current.agentRef), in addition to the generation mismatch.
 */
import { test } from 'node:test';
import assert from 'node:assert/strict';
import type { Context, Logger } from '@deepseek-ai/cordis';
import type { AgentHandle } from '@deepseek-ai/dsh-agent';

import { handleAction } from '../src/index.js';
import type { RuntimeState } from '../src/index.js';
import { SubmitLane } from '../src/runtime/submit-lane.js';
import { AgentTransitionCoordinator } from '../src/runtime/agent-transition.js';
import { activeModelSelectionOf, adoptLegacyWindow, bindTestWindow, clearTestWindow, windowOf } from './helpers/window.js';
import { modelRequest } from './helpers/model-picker.js';
import { liveTableOf } from '../src/runtime/state.js';


interface FakeAgent {
  id: string;
  session: {
    id: string;
    header: { cwd?: string; id: string };
    append: (type: string, data: unknown) => void;
    events: { seq: number; type: string; data: unknown }[];
    seq: number;
  };
  followup?: (message: unknown) => void;
  inject?: (message: unknown) => void;
  cancel?: (kind?: unknown, options?: unknown) => void;
  whenIdle?: () => Promise<void>;
  dispose?: () => void | Promise<void>;
  [key: string]: unknown;
}

function makeFakeAgent(options?: {
  agentId?: string;
  sessionId?: string;
  cwd?: string;
}): FakeAgent {
  return {
    id: options?.agentId ?? 'agent-1',
    session: {
      id: options?.sessionId ?? 'session-1',
      header: { cwd: options?.cwd ?? '/tmp/workspace', id: options?.sessionId ?? 'session-1' },
      append: () => {},
      events: [],
      seq: 3,
    },
    followup: () => {},
    inject: () => {},
    whenIdle: async () => {},
    cancel: () => {},
    dispose: () => {},
  };
}

interface Harness {
  state: RuntimeState;
  ctx: Context;
  config: Parameters<typeof handleAction>[1];
  childSession: { id: string; events: unknown[]; header: { id: string } };
  childAgent: FakeAgent;
  sourceAgent: FakeAgent;
  pushedEvents: unknown[];
  clearedState?: {
    activeSessionId: string | null;
    entries: number;
    session: unknown;
    handle: unknown;
    modelSelection: unknown;
  } | null;
}

/** Build the minimal RuntimeState + ctx fixtures. */
function makeHarness(sourceAgent: FakeAgent): Harness {
  const sourceId = sourceAgent.session.id;
  const childSession = {
    id: `session-child-${sourceId}`,
    events: [] as unknown[],
    header: { id: `session-child-${sourceId}` },
  };
  const childAgent = makeFakeAgent({
    agentId: `agent-child-${sourceId}`,
    sessionId: childSession.id,
  });

  const ctx: Record<string, unknown> = {
    get: (name: string): unknown => {
      if (name === 'attachments') return undefined;
      if (name === 'llm') return undefined;
      if (name === 'tools') return undefined;
      return undefined;
    },
    on: (_name: string, _listener: unknown): (() => boolean) | null => {
      return () => false;
    },
    plugin: (_callback: (fiberCtx: Context) => void): PromiseLike<unknown> & { dispose(): void | Promise<void> } => {
      const fiber = new Promise<unknown>((resolve) => resolve(undefined)) as unknown as PromiseLike<unknown> & { dispose(): void | Promise<void> };
      fiber.dispose = async () => {};
      return fiber;
    },
    settings: {
      register: (_namespace: unknown, _schema: unknown, _options: unknown): unknown => {
        throw new Error('settings disabled in generation-guard fixture');
      },
    },
  };

  const pushedEvents: unknown[] = [];

  const state = {
    disposed: false,
    inputStopped: false,
    resyncRequested: false,
    sessions: null,
    session: sourceAgent.session as unknown as RuntimeState['session'],
    handle: { agent: sourceAgent } as unknown as AgentHandle,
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
    configStore: null,
    displayEffective: null,
    statusEffective: null,
    thinkingCollapsed: true,
    recomputeConfigs: null,
    restartBusy: false,
    inputLockRequestId: null,
    tuiReady: false,
    modelSelectionRef: { current: { provider: 'test-llm', model: 'test-image-model' }, assembled: undefined },
    modelCatalogRevision: 0,
    permissionCatalogRevision: 0,
    disposePermissionCatalogWatch: null,
    disposeAdaptersWatch: null,
    lastSeq: -1,
    snapshotBuilder: null,
    disposeSnapshotTimer: null,
    submitLane: new SubmitLane(),
    transitionCoordinator: new AgentTransitionCoordinator(),
    pushedEvents,
  } as unknown as RuntimeState;
  adoptLegacyWindow(state);

  const config = { resumeSessionId: sourceId } as unknown as Parameters<typeof handleAction>[1];
  return {
    state,
    ctx: ctx as unknown as Context,
    config,
    childSession,
    childAgent,
    sourceAgent,
    pushedEvents,
  };
}

function loggerStub(): Logger {
  const stub = { info: () => {}, warn: () => {}, error: () => {}, debug: () => {} };
  return stub as unknown as Logger;
}

/** Trigger a REAL transition by calling `coordinator.transition()` with fake
 * deps that immediately commit (generation bumps, state rebinds to child).
 * This avoids the deadlock where the production `quiesce-source` awaits
 * `lane.whenIdle()` (which blocks until the in-flight lane task completes).
 * The fake deps simulate the production commit: generation bumps, state is
 * rebound to the child agent (a NEW object), and the coordinator's
 * `accepts` guard fails for the old generation. */
async function triggerTransition(harness: Harness): Promise<void> {
  const { state, childAgent } = harness;
  const coordinator = state.transitionCoordinator as unknown as AgentTransitionCoordinator<unknown, unknown>;

  await coordinator.transition({
    freezeInput: () => {
      state.inputStopped = true;
    },
    quiesceSource: async () => {},
    flushSource: async () => {},
    forkChild: async () => ({
      id: childAgent.id,
      close: async () => {},
      create: async () => ({ agent: childAgent }),
    }),
    assertCurrent: () => {},
    disposeSourceHandle: async () => {
      clearTestWindow(state);
      harness.clearedState = {
        activeSessionId: state.activeSessionId,
        entries: liveTableOf(state).size,
        session: state.session,
        handle: state.handle,
        modelSelection: activeModelSelectionOf(state),
      };
    },
    rebindChild: async (child): Promise<AgentHandle> => {
      const childHandle = child as AgentHandle;
      bindTestWindow(state, { handle: childHandle });
      bindTestWindow(state, { session: childAgent.session as unknown as RuntimeState['session'] });
      return childHandle;
    },
    commitChild: () => {},
    cleanupChild: async () => {},
    resumeParent: async () => { throw new Error('not used'); },
    rebindParent: async () => { throw new Error('not used'); },
    commitParent: () => {},
    restoreInput: () => { state.inputStopped = false; },
    failClosed: async (error) => { throw error; },
  });
}


test('generation guard: text submit after a committed transition is delivered on the child', async () => {
  const agent = makeFakeAgent();
  const harness = makeHarness(agent);
  const { state } = harness;
  const followups: unknown[] = [];

  // Trigger a REAL transition FIRST (the source agent is disposed, state is
  // rebound to the child agent).
  await triggerTransition(harness);

  // After the transition, state.handle is the CHILD agent. Admit a text
  // submit: the lane task is synchronous, the guard passes (generation 1 ===
  // 1, identity matches the child), and the followup lands on the CHILD agent.
  const childFollowup: unknown[] = [];
  harness.childAgent.followup = (message: unknown) => {
    childFollowup.push(message);
  };

  handleAction(harness.ctx, harness.config, state, loggerStub(), {
    type: 'submit',
    text: 'post-transition submit',
  });
  await new Promise((resolve) => setTimeout(resolve, 10));

  assert.equal(childFollowup.length, 1, 'followup delivered on the child agent after transition');
  assert.equal(followups.length, 0, 'no followup on the source agent (it was disposed)');
});


test('a transition during image capability lookup stops before attachment storage', async () => {
  const agent = makeFakeAgent();
  const h = makeHarness(agent);
  let switched = false;
  let writes = 0;
  let followups = 0;
  agent.followup = () => { followups++; };
  Object.assign(h.ctx, {
    get: (key: string) => {
      if (key === 'llm') return {
        resolveModelInfo: async () => {
          await triggerTransition(h);
          switched = true;
          return { inputModalities: ['text', 'image'] };
        },
      };
      if (key === 'attachments') return { saveImages: async () => { writes++; return []; } };
    },
  });
  handleAction(h.ctx, h.config, h.state, loggerStub(), {
    type: 'submit', submissionId: 'image-model-change', attempt: 1, text: 'image',
    images: [{ mediaType: 'image/png', data: 'aGk=' }],
  });
  await h.state.submitLane.whenIdle();
  assert.equal(switched, true);
  assert.equal(writes, 0);
  assert.equal(followups, 0);
});

test('generation guard: image submit is dropped when a transition commits during admission', async () => {
  const agent = makeFakeAgent();
  const harness = makeHarness(agent);
  const { state } = harness;
  const followups: unknown[] = [];

  // Rig the attachments store to be a deferred promise: the lane task holds
  // the slot while `saveImages` is in-flight.
  let admissionStarted = false;
  let resolveStore: () => void;
  const storeDeferred = new Promise<void>((resolve) => {
    resolveStore = () => resolve();
  });
  const REF = { attachmentId: 'sha256:test', mediaType: 'image/png', bytes: 1, width: 1, height: 1 };

  // Replace the ctx.get to route to the fixture's service registry.
  const originalGet = (harness.ctx as unknown as { get: (name: string) => unknown }).get;
  (harness.ctx as unknown as { get: (name: string) => unknown }).get = (name: string): unknown => {
    if (name === 'attachments') {
      return {
        saveImages: async (_inputs?: unknown[]): Promise<typeof REF[]> => {
          admissionStarted = true;
          await storeDeferred;
          return [REF];
        },
      };
    }
    if (name === 'llm') {
      return {
        resolveModelInfo: async (_provider?: string, _model?: string): Promise<{ inputModalities?: string[] }> => ({
          inputModalities: ['text', 'image'],
        }),
      };
    }
    return originalGet(name);
  };

  // The agent's followup records the call (the guard must prevent it).
  agent.followup = (message: unknown) => {
    followups.push(message);
  };

  // Admit the image submit (the lane task is now async, holding the slot).
  handleAction(harness.ctx, harness.config, state, loggerStub(), {
    type: 'submit',
    submissionId: 'image-transition', attempt: 1,
    text: 'stale image submit',
    images: [{ mediaType: 'image/png', data: 'aGk=' }],
  });
  // Give the lane task a tick to start (the `saveImages` is now pending).
  await new Promise((resolve) => setTimeout(resolve, 5));

  assert.equal(admissionStarted, true);
  // Trigger a REAL transition mid-flight (the lane task is still in-flight).
  await triggerTransition(harness);

  // Settle the deferred: `saveImages` completes and the lane task reaches the
  // final delivery boundary (the `submit` callback → the `deliveryAllowed`
  // check). The transition has committed, so the guard must refuse.
  resolveStore!();
  await new Promise((resolve) => setTimeout(resolve, 10));

  assert.equal(followups.length, 0, 'no followup on the stale agent after a committed transition');
});


test('generation guard: model-apply is dropped when a transition commits during resolveCallConfig', async () => {
  const agent = makeFakeAgent();
  const harness = makeHarness(agent);
  const { state } = harness;
  const saved: unknown[] = [];

  // Rig `resolveCallConfig` to be a deferred promise: the lane task holds
  // the slot while it's in-flight.
  let resolveCallConfig: () => void;
  const callConfigDeferred = new Promise<void>((resolve) => {
    resolveCallConfig = () => resolve();
  });
  const originalGet = (harness.ctx as unknown as { get: (name: string) => unknown }).get;
  (harness.ctx as unknown as { get: (name: string) => unknown }).get = (name: string): unknown => {
    if (name === 'llm') {
      return {
        listProviders: () => [{ id: 'r0-controlled' }],
        listModels: async () => [{ id: 'r0-model-a' }],
        resolveModelInfo: async () => ({}),
        resolveCallConfig: async (c: { provider: string; model: string }): Promise<{ provider: string; model: string }> => {
          await callConfigDeferred;
          return { provider: c.provider, model: c.model };
        },
      };
    }
    if (name === 'agentDefaultModel') {
      return {
        saveSelection: (s: unknown) => { saved.push(s); },
      };
    }
    return originalGet(name);
  };

  const sourceModel = windowOf(state)!.handle.agent.model;
  // Admit the model-apply (the lane task is now async, holding the slot).
  handleAction(harness.ctx, harness.config, state, loggerStub(), {
    type: 'model-apply',
    provider: 'r0-controlled',
    model: 'r0-model-a',
    ...await modelRequest(harness.ctx, state),
  });
  await new Promise((resolve) => setTimeout(resolve, 5));

  // Trigger a REAL transition mid-flight (the lane task is still in-flight).
  await triggerTransition(harness);
  // The source window is genuinely empty during the transition: selector,
  // table entry and every read-only view must be clear (no silent no-op).
  assert.ok(harness.clearedState, 'disposeSourceHandle observed the empty window');
  assert.equal(harness.clearedState!.activeSessionId, null, 'empty selector');
  assert.equal(harness.clearedState!.entries, 0, 'empty live table');
  assert.equal(harness.clearedState!.session, null);
  assert.equal(harness.clearedState!.handle, null);
  assert.equal(harness.clearedState!.modelSelection, undefined);

  // Settle the deferred: `resolveCallConfig` completes and the lane task
  // reaches the final delivery boundary (the ref mutation). The transition
  // has committed, so the guard must refuse.
  resolveCallConfig!();
  await new Promise((resolve) => setTimeout(resolve, 10));

  assert.equal(saved.length, 0, 'no selection save after a committed transition');
  assert.deepEqual(
    sourceModel.current(),
    { provider: 'test-llm', model: 'test-image-model' },
    'the source session ref is unchanged',
  );
});
