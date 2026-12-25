import { test } from 'node:test';
import assert from 'node:assert/strict';

import {
  AGENT_TRANSITION_PHASES,
  SWITCH_OBSERVE_PHASES,
  AgentTransitionCoordinator,
  TransitionInProgressError,
  type AgentTransitionDependencies,
  type SwitchObserveDependencies,
} from '../src/runtime/agent-transition.js';

type Handle = { id: string };
type Binding = { id: string };

function fixture(fail?: string) {
  const events: string[] = [];
  let frozen = false;
  let published = 1;
  let maxPublished = 1;
  let releaseFork: (() => void) | undefined;
  const gate = new Promise<void>((resolve) => { releaseFork = resolve; });
  const step = async (name: string): Promise<void> => {
    events.push(name);
    if (fail === name) throw new Error(name);
  };
  const deps: AgentTransitionDependencies<Handle, Binding> = {
    freezeInput: async () => { frozen = true; await step('freeze-input'); },
    quiesceSource: () => step('quiesce-source'),
    flushSource: () => step('flush-source'),
    forkChild: async () => {
      await step('fork-child');
      if (fail === 'gate-fork') await gate;
      return {
        id: 'child',
        close: () => step('close-data'),
        create: async () => { await step('create-child'); return { id: 'child' }; },
      };
    },
    assertCurrent: released => {
      if (fail === (released ? 'expired-after-dispose' : 'expired-before-dispose')) throw new Error('expired');
    },
    disposeSourceHandle: async () => { await step('dispose-source-handle'); published = 0; },
    rebindChild: async () => { await step('rebind-child'); return { id: 'child-binding' }; },
    commitChild: async () => { published += 1; maxPublished = Math.max(maxPublished, published); await step('commit-child'); },
    cleanupChild: () => { published = 0; return step('cleanup-child'); },
    resumeParent: async () => { await step('resume-parent'); return { id: 'parent' }; },
    rebindParent: async () => { await step('rebind-parent'); return { id: 'parent-binding' }; },
    commitParent: async () => { published += 1; maxPublished = Math.max(maxPublished, published); await step('commit-parent'); },
    restoreInput: async () => { await step('restore-input'); frozen = false; },
    failClosed: () => step('fail-closed'),
  };
  return { deps, events, get frozen() { return frozen; }, get maxPublished() { return maxPublished; }, releaseFork: () => releaseFork?.() };
}

test('success preserves the exact public transition sequence and one published binding', async () => {
  const coordinator = new AgentTransitionCoordinator<Handle, Binding>();
  const f = fixture();
  const outcome = await coordinator.transition(f.deps);
  assert.deepEqual(outcome, { status: 'committed', generation: 1 });
  assert.deepEqual(f.events, AGENT_TRANSITION_PHASES);
  assert.equal(f.maxPublished, 1);
  assert.equal(f.frozen, false);
});

test('a concurrent transition is rejected', async () => {
  const coordinator = new AgentTransitionCoordinator<Handle, Binding>();
  const f = fixture('gate-fork');
  const first = coordinator.transition(f.deps);
  await new Promise((resolve) => setImmediate(resolve));
  await assert.rejects(() => coordinator.transition(f.deps), TransitionInProgressError);
  f.releaseFork();
  await first;
});

test('pre-dispose failure cleans child and restores source input without persistence recovery', async () => {
  const coordinator = new AgentTransitionCoordinator<Handle, Binding>();
  const f = fixture('expired-before-dispose');
  const outcome = await coordinator.transition(f.deps);
  assert.equal(outcome.status, 'rolled-back');
  assert.equal(outcome.generation, 1);
  assert.deepEqual(f.events.slice(-2), ['close-data', 'restore-input']);
  assert.equal(f.events.includes('resume-parent'), false);
  assert.equal(f.frozen, false);
});

for (const failingStage of ['expired-after-dispose', 'create-child', 'rebind-child', 'commit-child'] as const) {
  test(`post-dispose ${failingStage} failure recovers parent under a new generation`, async () => {
    const coordinator = new AgentTransitionCoordinator<Handle, Binding>();
    const f = fixture(failingStage);
    const outcome = await coordinator.transition(f.deps);
    assert.equal(outcome.status, 'rolled-back');
    assert.equal(outcome.generation, 2);
    assert.deepEqual(f.events.slice(-4), ['resume-parent', 'rebind-parent', 'commit-parent', 'restore-input']);
    assert.deepEqual(f.events.filter(stage => ['cleanup-child', 'close-data'].includes(stage)),
      failingStage === 'expired-after-dispose' ? ['close-data'] : failingStage === 'create-child' ? [] : ['cleanup-child']);
    assert.equal(f.maxPublished, 1);
    assert.equal(f.frozen, false);
  });
}

for (const [recoveryFailure, dependencyKey] of [
  ['resume-parent', 'resumeParent'],
  ['rebind-parent', 'rebindParent'],
] as const) {
  test(`fatal ${recoveryFailure} failure stays frozen and fails closed`, async () => {
    const coordinator = new AgentTransitionCoordinator<Handle, Binding>();
    const f = fixture('create-child');
    const original = f.deps[dependencyKey];
    f.deps[dependencyKey] = (async (...args: never[]) => {
      await (original as (...args: never[]) => Promise<unknown>)(...args);
      throw new Error(recoveryFailure);
    }) as never;
    const outcome = await coordinator.transition(f.deps);
    assert.equal(outcome.status, 'fatal');
    assert.equal(outcome.generation, 2);
    assert.equal(f.events.at(-1), 'fail-closed');
    assert.equal(f.events.includes('restore-input'), false);
    assert.equal(f.frozen, true);
  });
}

test('delivery guard rejects stale generation, session, and agent identity', async () => {
  const coordinator = new AgentTransitionCoordinator<Handle, Binding>();
  const agent = {};
  const identity = { sessionId: 'source', agentRef: agent };
  const stale = coordinator.capture(identity);
  assert.equal(coordinator.accepts(stale, identity), true);
  await coordinator.transition(fixture().deps);
  assert.equal(coordinator.accepts(stale, identity), false);
  const current = coordinator.capture({ sessionId: 'child', agentRef: agent });
  assert.equal(coordinator.accepts(current, { sessionId: 'other', agentRef: agent }), false);
  assert.equal(coordinator.accepts(current, { sessionId: 'child', agentRef: {} }), false);
  assert.equal(coordinator.accepts(current, { sessionId: 'child', agentRef: agent }), true);
});

test('failure to close unclaimed data preserves the original error and unlocks the parent', async () => {
  const coordinator = new AgentTransitionCoordinator<Handle, Binding>();
  const f = fixture('expired-before-dispose');
  const prepare = f.deps.forkChild;
  f.deps.forkChild = async () => {
    const fork = await prepare();
    fork.close = async () => { throw new Error('close failed'); };
    return fork;
  };
  const outcome = await coordinator.transition(f.deps);
  assert.equal(outcome.status, 'rolled-back');
  assert.ok(outcome.error instanceof AggregateError);
  assert.deepEqual(outcome.error.errors.map(e => e.message), ['expired', 'close failed']);
  assert.equal(f.frozen, false);
  assert.equal(f.events.includes('dispose-source-handle'), false);
});

test('child cleanup runs exactly once on a failed transition', async () => {
  const coordinator = new AgentTransitionCoordinator<Handle, Binding>();
  const f = fixture('rebind-child');
  await coordinator.transition(f.deps);
  assert.equal(f.events.filter((event) => event === 'cleanup-child').length, 1);
});

// resume-existing（`transitionToExisting`）已随 被
// `transitionObserve` 取代并删除；本用例保留 fork 半边（`disposeSourceHandle`
// 相位仍只属 fork 序）。
for (const partialRelease of [false, true]) {
  test(`source disposal rejection fails closed (partial=${partialRelease})`, async () => {
    const coordinator = new AgentTransitionCoordinator<Handle, Binding>();
    const f = fixture();
    let released = false;
    f.deps.disposeSourceHandle = async () => {
      released = partialRelease;
      throw new Error('source disposal failed');
    };
    const outcome = await coordinator.transition(f.deps);
    assert.equal(released, partialRelease);
    assert.equal(f.events.filter(e => e === 'close-data').length, 1);
    assert.ok(!f.events.includes('create-child'));
    assert.equal(outcome.status, 'fatal');
    assert.equal(f.events.at(-1), 'fail-closed');
    assert.ok(!f.events.includes('restore-input'));
    assert.ok(!f.events.some(event => event.startsWith('resume-')));
    assert.equal(coordinator.inProgress, false);
  });
}


type ObserveTarget = { id: string };
type ObserveBinding = { id: string };

function observeFixture(fail?: string) {
  const events: string[] = [];
  let published = 1;
  let maxPublished = 1;
  let registered = false;
  const step = async (name: string): Promise<void> => {
    events.push(name);
    if (fail === name) throw new Error(name);
  };
  const deps: SwitchObserveDependencies<ObserveTarget, ObserveBinding> = {
    freezeInput: () => step('freeze-input'),
    flushSource: () => step('flush-source'),
    registerSource: async () => {
      await step('register-source');
      registered = true;
      published = 0; // 观察窗口腾出（= 旧序 dispose 的「取消发布」语义位）
    },
    rebindTarget: async () => {
      await step('rebind-target');
      return { id: 'target' };
    },
    commitTarget: async () => {
      published += 1;
      maxPublished = Math.max(maxPublished, published);
      await step('commit-target');
    },
    cleanupTarget: () => step('cleanup-target'),
    rebindSource: async () => {
      await step('rebind-source');
      return { id: 'source-binding' };
    },
    commitSource: async () => {
      published += 1;
      maxPublished = Math.max(maxPublished, published);
      await step('commit-source');
    },
    restoreInput: async () => {
      await step('restore-input');
    },
    failClosed: () => step('fail-closed'),
  };
  return { deps, events, get maxPublished() { return maxPublished; }, get registered() { return registered; } };
}

test('switch-observe 成功路径保持保活相位序且至多一个 published binding', async () => {
  const coordinator = new AgentTransitionCoordinator<Handle, Binding>();
  const f = observeFixture();
  const outcome = await coordinator.transitionObserve(f.deps);
  assert.deepEqual(outcome, { status: 'committed', generation: 1 });
  assert.deepEqual(f.events, [...SWITCH_OBSERVE_PHASES]);
  assert.equal(f.maxPublished, 1);
});

test('switch-observe register 前失败：仅恢复输入，零 rebind-source（什么都没换）', async () => {
  const coordinator = new AgentTransitionCoordinator<Handle, Binding>();
  const f = observeFixture('flush-source');
  const outcome = await coordinator.transitionObserve(f.deps);
  assert.equal(outcome.status, 'rolled-back');
  assert.equal(outcome.generation, 1);
  assert.equal(f.events.at(-1), 'restore-input');
  assert.equal(f.events.includes('rebind-source'), false);
  assert.equal(f.events.includes('cleanup-target'), false, 'target was never created');
});

test('switch-observe rebind 失败：新 generation 下 rollback 重绑活的 source（零 persistence resume）', async () => {
  const coordinator = new AgentTransitionCoordinator<Handle, Binding>();
  const f = observeFixture('rebind-target');
  const outcome = await coordinator.transitionObserve(f.deps);
  assert.equal(outcome.status, 'rolled-back');
  assert.equal(outcome.generation, 2, 'rollback publishes a fresh recovery generation');
  assert.deepEqual(f.events.slice(-4), ['rebind-target', 'rebind-source', 'commit-source', 'restore-input']);
  assert.equal(f.maxPublished, 1);
});

test('switch-observe source 重绑自身失败 → fatal（fail closed，不恢复输入）', async () => {
  const coordinator = new AgentTransitionCoordinator<Handle, Binding>();
  const f = observeFixture('rebind-target');
  const original = f.deps.rebindSource;
  f.deps.rebindSource = async (generation) => {
    await original(generation);
    throw new Error('rebind-source');
  };
  const outcome = await coordinator.transitionObserve(f.deps);
  assert.equal(outcome.status, 'fatal');
  assert.equal(f.events.at(-1), 'fail-closed');
  assert.equal(f.events.includes('restore-input'), false);
});

test('switch-observe 与既有 transition 共享单飞（并发即拒绝）', async () => {
  const coordinator = new AgentTransitionCoordinator<Handle, Binding>();
  const f = observeFixture();
  const pending = coordinator.transitionObserve(f.deps);
  await assert.rejects(
    () => coordinator.transitionObserve(observeFixture().deps),
    TransitionInProgressError,
  );
  await pending;
});

// fix: rolled-back outcomes must surface the original host
// error through logger.error (the user-facing command_result is neutral).
import { describeTransitionError } from '../src/runtime/agent-transition.js';
import { logTransitionRollback } from '../src/index.js';
import type { Logger } from '@deepseek-ai/cordis';

function errorCapturingLogger(): Logger & { errors: string[] } {
  const errors: string[] = [];
  const logger = {
    info: () => {},
    warn: () => {},
    error: (message: string) => { errors.push(message); },
    debug: () => {},
  };
  return Object.assign(logger, { errors }) as unknown as Logger & { errors: string[] };
}

test('describeTransitionError keeps the Error stack/message and stringifies the rest', () => {
  const original = new Error('SessionFormatUnsupportedError: session contains event type "dsh-build/shell"');
  assert.equal(describeTransitionError(original), original.stack ?? original.message);
  assert.ok(describeTransitionError(original).includes('SessionFormatUnsupportedError'));
  assert.equal(describeTransitionError('plain refusal'), 'plain refusal');
});

test('logTransitionRollback logs the ORIGINAL host error only on rolled-back outcomes', () => {
  const logger = errorCapturingLogger();
  const original = new Error('session "session-x" contains event type "dsh-build/shell" (seq 3337) unknown to this harness');

  logTransitionRollback(logger, { status: 'rolled-back', error: original }, 'in-process switch');
  assert.equal(logger.errors.length, 1);
  assert.ok(logger.errors[0]!.startsWith('[dsh-build-tui] in-process switch rolled back:'));
  assert.ok(logger.errors[0]!.includes('dsh-build/shell'), 'the original host error text must reach the log');

  logTransitionRollback(logger, { status: 'committed' }, 'in-process switch');
  assert.equal(logger.errors.length, 1, 'committed outcomes must not log');
});
