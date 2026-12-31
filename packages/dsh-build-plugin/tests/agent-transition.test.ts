import { test } from 'node:test';
import assert from 'node:assert/strict';

import {
  SWITCH_OBSERVE_PHASES,
  AgentTransitionCoordinator,
  TransitionInProgressError,
  type SwitchObserveDependencies,
} from '../src/runtime/agent-transition.js';

test('delivery guard rejects stale generation, session, and agent identity', async () => {
  const coordinator = new AgentTransitionCoordinator();
  const agent = {};
  const identity = { sessionId: 'source', agentRef: agent };
  const stale = coordinator.capture(identity);
  assert.equal(coordinator.accepts(stale, identity), true);
  await coordinator.transitionObserve(observeFixture().deps);
  assert.equal(coordinator.accepts(stale, identity), false);
  const current = coordinator.capture({ sessionId: 'child', agentRef: agent });
  assert.equal(coordinator.accepts(current, { sessionId: 'other', agentRef: agent }), false);
  assert.equal(coordinator.accepts(current, { sessionId: 'child', agentRef: {} }), false);
  assert.equal(coordinator.accepts(current, { sessionId: 'child', agentRef: agent }), true);
});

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
  const coordinator = new AgentTransitionCoordinator();
  const f = observeFixture();
  const outcome = await coordinator.transitionObserve(f.deps);
  assert.deepEqual(outcome, { status: 'committed', generation: 1 });
  assert.deepEqual(f.events, [...SWITCH_OBSERVE_PHASES]);
  assert.equal(f.maxPublished, 1);
});

test('switch-observe register 前失败：仅恢复输入，零 rebind-source（什么都没换）', async () => {
  const coordinator = new AgentTransitionCoordinator();
  const f = observeFixture('flush-source');
  const outcome = await coordinator.transitionObserve(f.deps);
  assert.equal(outcome.status, 'rolled-back');
  assert.equal(outcome.generation, 1);
  assert.equal(f.events.at(-1), 'restore-input');
  assert.equal(f.events.includes('rebind-source'), false);
  assert.equal(f.events.includes('cleanup-target'), false, 'target was never created');
});

test('switch-observe rebind 失败：新 generation 下 rollback 重绑活的 source（零 persistence resume）', async () => {
  const coordinator = new AgentTransitionCoordinator();
  const f = observeFixture('rebind-target');
  const outcome = await coordinator.transitionObserve(f.deps);
  assert.equal(outcome.status, 'rolled-back');
  assert.equal(outcome.generation, 2, 'rollback publishes a fresh recovery generation');
  assert.deepEqual(f.events.slice(-4), ['rebind-target', 'rebind-source', 'commit-source', 'restore-input']);
  assert.equal(f.maxPublished, 1);
});

test('switch-observe source 重绑自身失败 → fatal（fail closed，不恢复输入）', async () => {
  const coordinator = new AgentTransitionCoordinator();
  const f = observeFixture('rebind-target');
  const original = f.deps.rebindSource;
  f.deps.rebindSource = async (generation, delivery) => {
    await original(generation, delivery);
    throw new Error('rebind-source');
  };
  const outcome = await coordinator.transitionObserve(f.deps);
  assert.equal(outcome.status, 'fatal');
  assert.equal(f.events.at(-1), 'fail-closed');
  assert.equal(f.events.includes('restore-input'), false);
});

test('switch-observe cleans the prepared target once before restoring its source', async () => {
  const coordinator = new AgentTransitionCoordinator();
  const f = observeFixture('commit-target');
  const outcome = await coordinator.transitionObserve(f.deps);
  assert.equal(outcome.status, 'rolled-back');
  assert.deepEqual(f.events.slice(-5), ['commit-target', 'cleanup-target', 'rebind-source', 'commit-source', 'restore-input']);
});

test('switch-observe 并发切换即拒绝', async () => {
  const coordinator = new AgentTransitionCoordinator();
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
