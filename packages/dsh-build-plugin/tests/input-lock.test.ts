import { CommandDefinitionId } from '@deepseek-ai/dsh-commands';
/**
 * Rust↔TS input-ship handshake.
 *
 * 覆盖：
 * - `submit` / `command-submit` 在 `inputStopped` 期不再静默 return —— 可见
 *   反馈 + `draft_restore` 把原文放回 composer（草稿保留语义：settle 后仍可
 *   提交，不自动补发 —— 旧 generation 交付被拒 + TUI 无重试权）；
 * - `/new` 真切换：`input_lock` 先于 `session_reset`、settle 后
 *   `input_unlock` 与 lock 的 requestId 严格配对；
 * - guard 拒绝路径（already_current）也一锁一放，绝不留死锁；
 * - fork 无 turn/end 时的可见拒绝发生在冻结之前 —— 不推任何 lock；
 * `commands` DTO 携带 `takesOverInput`（overlay 声明面：无 Rust
 *   命令名子集），无此元数据的命令原样。
 */
import { test } from 'node:test';
import assert from 'node:assert/strict';
import type { Context, Logger } from '@deepseek-ai/cordis';
import type { AgentHandle } from '@deepseek-ai/dsh-agent';

import { composeRuntimeCallbacks, handleAction, newSessionFromCommand, switchIntoSession } from '../src/index.js';
import type { RuntimeState } from '../src/index.js';
import { CommandBridge } from '../src/commands.js';
import type { CommandBridgeOptions, CommandRuntimeLike } from '../src/commands.js';
import { setUiLocale, t } from '../src/i18n.js';
import { AgentTransitionCoordinator } from '../src/runtime/agent-transition.js';
import type { NativeBinding, PluginConfig, PresentationEvent, TuiAction } from '../src/types.js';
import { adoptLegacyWindow, bindTestWindow, windowOf } from './helpers/window.js';

setUiLocale('zh');

function loggerStub(): Logger {
  return { info: () => {}, warn: () => {}, error: () => {}, debug: () => {} } as unknown as Logger;
}

interface Harness {
  ctx: Context;
  config: PluginConfig;
  state: RuntimeState;
  logger: Logger;
  pushed: PresentationEvent[];
  followups: unknown[];
  sessionsGet: (id: string) => unknown;
}

function makeHarness(options: { sessionEvents?: Array<{ type: string }>; sessionsGet?: (id: string) => unknown } = {}): Harness {
  const sessionId = 'session-1';
  const pushed: PresentationEvent[] = [];
  const followups: unknown[] = [];
  const events = options.sessionEvents ?? [{ type: 'permission/preset' }];
  const sourceAgent = {
    id: 'agent-1',
    status: 'idle',
    session: {
      id: sessionId,
      header: { cwd: '/tmp/workspace', id: sessionId },
      seq: events.length,
      snapshotEvents: () => events,
      append: () => {},
    },
    ctx: { get: () => undefined, on: () => () => false },
    followup: (message: unknown) => followups.push(message),
    inject: () => {},
    steer: () => {},
    cancel: () => {},
    whenIdle: async () => {},
    dispose: async () => {},
  };
  const freshAgent = {
    ...sourceAgent,
    id: 'agent-fresh',
    session: { ...sourceAgent.session, id: 'session-fresh' },
  };
  const native: NativeBinding = {
    startTui: () => {},
    pushEvents: (batch) => pushed.push(...batch),
    dispose: () => {},
  };
  const ctx = {
    get: (name: string): unknown => {
      if (name === 'agents') {
        return {
          resume: async (opts: { resumeSessionId: string }) => {
            void opts;
            return { agent: sourceAgent, dispose: async () => {} } as unknown as AgentHandle;
          },
          create: async (opts: { sessionId: string }) => {
            void opts;
            return { agent: freshAgent, dispose: async () => {} } as unknown as AgentHandle;
          },
        };
      }
      if (name === 'sessionPersistence') {
        return { list: async () => [{ header: { id: sessionId, createdAt: 1, cwd: '/tmp/workspace' } }] };
      }
      return undefined;
    },
    on: () => () => false,
    settings: {
      register: () => ({ get: () => ({}), watch: () => () => {}, update: async () => {} }),
    },
  } as unknown as Context;
  const state = {
    disposed: false,
    inputStopped: false,
    resyncRequested: false,
    sessions: { flush: async () => {}, get: options.sessionsGet ?? (() => undefined), list: () => [] },
    session: sourceAgent.session,
    handle: { agent: sourceAgent, dispose: async () => {} } as unknown as AgentHandle,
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
    lastSeq: events.length - 1,
    snapshotBuilder: null,
    disposeSnapshotTimer: null,
    workSurfaces: null,
    fileReferenceQuery: null,
    transitionCoordinator: new AgentTransitionCoordinator(),
    durableTurnLoadWatermark: 0,
  } as unknown as RuntimeState;
  adoptLegacyWindow(state);
  return {
    ctx,
    config: { batchDelayMs: 1 } as unknown as PluginConfig,
    state,
    logger: loggerStub(),
    pushed,
    followups,
    sessionsGet: options.sessionsGet ?? (() => undefined),
  };
}

const flush = (): Promise<void> => new Promise((resolve) => setTimeout(resolve, 0));

interface LockEvent {
  kind: 'input_lock';
  payload: { requestId: string; reason: string };
}
const lockEvents = (harness: Harness): LockEvent[] =>
  harness.pushed.filter((e) => e.kind === "input_lock") as unknown as LockEvent[];
const unlockEvents = (harness: Harness): PresentationEvent[] =>
  harness.pushed.filter((e) => e.kind === 'input_unlock');


test('inputStopped 期的 submit：可见反馈 + draft_restore 原文放回，绝不静默', () => {
  const harness = makeHarness();
  harness.state.inputStopped = true;
  handleAction(harness.ctx, harness.config, harness.state, harness.logger, {
    type: 'submit',
    text: '重要的草稿',
  } as TuiAction);
  const restored = harness.pushed.filter((e) => e.kind === 'draft_restore');
  assert.equal(restored.length, 1, '原文必须排队放回 composer');
  assert.deepEqual((restored[0]!.payload as { text: string }).text, '重要的草稿');
  const results = harness.pushed.filter((e) => e.kind === 'command_result');
  assert.equal(results.length, 1, '一条可见反馈');
  assert.match((results[0]!.payload as { text: string }).text, /未发送/);
  assert.deepEqual(harness.followups, [], '冻结期绝无派发');
});

test('inputStopped 期的 command-submit：命令行同样放回 composer', () => {
  const harness = makeHarness();
  harness.state.inputStopped = true;
  bindTestWindow(harness.state, { commandBridge: {} as never });
  handleAction(harness.ctx, harness.config, harness.state, harness.logger, {
    type: 'command-submit',
    line: '/model',
  } as TuiAction);
  const restored = harness.pushed.filter((e) => e.kind === 'draft_restore');
  assert.equal(restored.length, 1);
  assert.deepEqual((restored[0]!.payload as { text: string }).text, '/model');
});

test('inputStopped 期空文本 submit：可见反馈但无 draft_restore（无原文可回放）', () => {
  const harness = makeHarness();
  harness.state.inputStopped = true;
  handleAction(harness.ctx, harness.config, harness.state, harness.logger, {
    type: 'submit',
    text: '   ',
  } as TuiAction);
  assert.equal(harness.pushed.filter((e) => e.kind === 'draft_restore').length, 0);
});

test('inputStopped 期 image-only submit：按 submissionId 拒绝并让 Rust 还原 chips', () => {
  const harness = makeHarness();
  harness.state.inputStopped = true;
  handleAction(harness.ctx, harness.config, harness.state, harness.logger, {
    type: 'submit',
    text: '',
    images: [{ mediaType: 'image/png', data: 'aGVsbG8=' }],
    attempt: 1, submissionId: 'img-residual-only',
  } as TuiAction);
  const rejected = harness.pushed.filter((e) => e.kind === 'image-submit-rejected');
  assert.equal(rejected.length, 1, 'image submit uses its associated reject handshake');
  assert.deepEqual(rejected[0]!.payload, {
    instance: windowOf(harness.state)!.instance, attempt: 1, submissionId: 'img-residual-only',
    reason: 'rejected: session switch in progress',
  });
  assert.equal(harness.pushed.filter((e) => e.kind === 'draft_restore').length, 0, 'do not restore text-only and lose chips');
  assert.equal(harness.pushed.filter((e) => e.kind === 'command_result').length, 1, 'rejection remains visible');
  assert.deepEqual(harness.followups, [], 'frozen image submit is never delivered');
});

test('inputStopped 期 text+image submit：单一 image reject 恢复完整草稿', () => {
  const harness = makeHarness();
  harness.state.inputStopped = true;
  handleAction(harness.ctx, harness.config, harness.state, harness.logger, {
    type: 'submit',
    text: '请看这张图 [Image #1]',
    images: [{ mediaType: 'image/png', data: 'aGVsbG8=' }],
    attempt: 1, submissionId: 'img-residual-with-text',
  } as TuiAction);
  assert.equal(harness.pushed.filter((e) => e.kind === 'image-submit-rejected').length, 1);
  assert.equal(harness.pushed.filter((e) => e.kind === 'draft_restore').length, 0, 'the image reject restores both text and chips');
  assert.equal(harness.pushed.filter((e) => e.kind === 'command_result').length, 1);
});

test('a stale Shell submission is returned to its source conversation', () => {
  const harness = makeHarness();
  harness.state.inputStopped = true;
  const source = windowOf(harness.state)!;
  handleAction(harness.ctx, harness.config, harness.state, harness.logger, {
    type: 'shell-execute',
    origin: { sessionId: source.sessionId, instance: source.instance, generation: 0, pane: 'main' },
    sessionId: 'stale-command-target',
    attempt: 1, submissionId: 'shell-residual',
    command: 'printf safe',
  });
  const rejected = harness.pushed.filter(e => e.kind === 'shell-submit-rejected');
  assert.equal(rejected.length, 1);
  assert.equal(rejected[0]?.sessionId, source.sessionId);
  assert.deepEqual(rejected[0]?.payload, {
    instance: source.instance, attempt: 1, submissionId: 'shell-residual',
    reason: t('terminal.session_changed'),
  });
  assert.deepEqual(harness.followups, []);
});


test('/new 真切换：input_lock 先行、input_unlock 与 requestId 严格配对', async () => {
  const harness = makeHarness({ sessionEvents: [{ type: 'user/message' }] });
  harness.state.callbacks = composeRuntimeCallbacks(harness.ctx, harness.config, harness.state, harness.logger);
  await newSessionFromCommand(harness.ctx, harness.config, harness.state, harness.logger);
  await flush();
  const locks = lockEvents(harness);
  assert.equal(locks.length, 1, '恰好一次加锁');
  const unlocks = unlockEvents(harness);
  assert.equal(unlocks.length, 1, '恰好一次解锁（restoreInput 释放，finally 幂等）');
  const lockPayload = locks[0]!.payload as { requestId: string; reason: string };
  assert.equal(lockPayload.reason, 'switch');
  assert.equal(
    (unlocks[0]!.payload as { requestId: string }).requestId,
    lockPayload.requestId,
    'request-ID 严格配对',
  );
  const lockIndex = harness.pushed.findIndex((e) => e.kind === 'input_lock');
  const resetIndex = harness.pushed.findIndex((e) => e.kind === 'session_reset');
  const unlockIndex = harness.pushed.findIndex((e) => e.kind === 'input_unlock');
  assert.ok(lockIndex < resetIndex, 'lock 必须先于 rebind 的 session_reset');
  assert.ok(resetIndex < unlockIndex, 'session_reset（天然自愈）先于显式 unlock');
  assert.equal(harness.state.inputLockRequestId, null, '释放后请求簿记清零');
});

test('guard 拒绝路径（already_current）：一锁一放，绝不留死锁', async () => {
  const harness = makeHarness();
  harness.state.callbacks = composeRuntimeCallbacks(harness.ctx, harness.config, harness.state, harness.logger);
  await switchIntoSession(harness.ctx, harness.config, harness.state, harness.logger, 'session-1');
  await flush();
  const locks = lockEvents(harness);
  const unlocks = unlockEvents(harness);
  assert.equal(locks.length, 1);
  assert.equal(unlocks.length, 1);
  assert.equal(
    (locks[0]!.payload as { requestId: string }).requestId,
    (unlocks[0]!.payload as { requestId: string }).requestId,
  );
  assert.equal(harness.pushed.filter((e) => e.kind === 'session_reset').length, 0, '没有切换');
  assert.equal(harness.state.inputLockRequestId, null);
});

test('fork 无 turn/end：可见拒绝发生在冻结之前，零 lock', () => {
  const harness = makeHarness({ sessionEvents: [{ type: 'permission/preset' }] });
  const { sessionId, instance } = windowOf(harness.state)!;
  const window = { sessionId, generation: 1, instance };
  harness.state.deliveredWindow = window;
  handleAction(harness.ctx, harness.config, harness.state, harness.logger, {
    type: 'fork-apply', scope: 'timeline', sessionId, generation: 1,
    origin: { ...window, pane: 'main' }, boundary: 0, projectionRevision: 0,
  });
  assert.equal(lockEvents(harness).length, 0, '拒绝路径不冻结输入');
  assert.equal(unlockEvents(harness).length, 0);
  const results = harness.pushed.filter((e) => e.kind === 'command_result');
  assert.equal(results.length, 1);
  assert.equal((results[0]!.payload as { text: string }).text, t('fork.stale_boundary'));
});


interface RegistrySpy {
  registered: Array<{ name: string }>;
}

function dtoTestHarness(): { bridge: CommandBridge; events: PresentationEvent[]; spy: RegistrySpy } {
  const events: PresentationEvent[] = [];
  const spy: RegistrySpy = { registered: [] };
  const agent = {
    id: 'agent-1',
    status: 'idle',
    session: { id: 's1', header: { cwd: '/w' }, seq: 0, snapshotEvents: () => [] },
    ctx: { get: () => undefined, on: () => () => false },
  } as unknown as import('@deepseek-ai/dsh-agent').Agent;
  const bridge = new CommandBridge(
    (event) => events.push(event),
    () => {},
    {
      displayPickerEvent: () => ({ seq: 0xffffffff, kind: 'display_picker', payload: {}, control: true }),
      statusPickerEvent: () => ({ seq: 0xffffffff, kind: 'status_picker', payload: {}, control: true }),
      screenModeEvent: () => ({ seq: 0xffffffff, kind: 'screen_mode', payload: {}, control: true }),
      expandEvent: () => ({ seq: 0xffffffff, kind: 'expand', payload: {}, control: true }),
    } as unknown as CommandBridgeOptions,
  );
  const registry: CommandRuntimeLike = {
    list: () => [
      { name: 'copy', description: 'copy' },
      { name: 'fork', description: 'fork' },
      { name: 'model', description: 'model' },
      { name: 'permission', description: 'permission', definitionId: CommandDefinitionId('@deepseek-ai/dsh-permission-presets') },
      { name: 'resume', description: 'resume' },
      { name: 'sessions', description: 'sessions' },
      { name: 'usage', description: 'usage' },
    ],
    register: ((definition: { name: string }) => {
      spy.registered.push(definition);
      return () => {};
    }) as never,
    execute: async () => ({ kind: 'unknown' }),
  };
  bridge.install({ commands: registry, on: () => () => false } as never, agent);
  return { bridge, events, spy };
}

test('commands 视图声明 takesOverInput：开模态/转型命令在册，普通命令不带', () => {
  const { events } = dtoTestHarness();
  const view = events.find((e) => e.kind === 'commands');
  assert.ok(view, 'registry 视图已推送');
  const commands = (view!.payload as { commands: Array<{ name: string; takesOverInput?: boolean; submitBare?: boolean }> }).commands;
  const byName = new Map(commands.map((c) => [c.name, c]));
  for (const name of ['resume', 'sessions', 'fork', 'model', 'permission', 'usage']) {
    assert.equal(byName.get(name)!.takesOverInput, true, `/${name} 声明接管输入`);
  }
  assert.equal(byName.get('copy')!.takesOverInput, undefined, '/copy 不声明');
  assert.equal(byName.get('permission')!.submitBare, true, 'R1 submitBare 装饰不受影响');
});
