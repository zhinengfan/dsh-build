import { test } from 'node:test';
import assert from 'node:assert/strict';
import type { Context, Logger } from '@deepseek-ai/cordis';
import type { AgentHandle } from '@deepseek-ai/dsh-agent';

import { composeRuntimeCallbacks, handleAction, newSessionFromCommand } from '../src/index.js';
import type { RuntimeState } from '../src/index.js';
import { CommandBridge } from '../src/commands.js';
import type { CommandRuntimeLike } from '../src/commands.js';
import { setUiLocale } from '../src/i18n.js';
import { applyAgentPreset, pushAgentPreset } from '../src/runtime/agent-preset.js';
import { AgentTransitionCoordinator } from '../src/runtime/agent-transition.js';
import type { NativeBinding, PluginConfig, PresentationEvent, TuiAction } from '../src/types.js';
import { adoptLegacyWindow, bindTestWindow, windowOf } from './helpers/window.js';

setUiLocale('zh');

function loggerStub(): Logger {
  return { info: () => {}, warn: () => {}, error: () => {}, debug: () => {} } as unknown as Logger;
}

interface HarnessOptions {
  blank?: boolean;
  nextStep?: unknown[];
  nextTurn?: unknown[];
  running?: boolean;
  presets?: object;
  sessionEvents?: Array<{ type: string }>;
  /** Session id of the live agent (default `session-1`). */
  sessionId?: string;
}

interface Harness {
  ctx: Context;
  config: PluginConfig;
  state: RuntimeState;
  logger: Logger;
  pushed: PresentationEvent[];
  /** Every `agents.create` / `agents.resume` call, in order. */
  agentCalls: string[];
}

function makeHarness(options: HarnessOptions = {}): Harness {
  const sessionId = options.sessionId ?? 'session-1';
  const pushed: PresentationEvent[] = [];
  const agentCalls: string[] = [];
  const events = options.sessionEvents ?? [{ type: 'permission/preset' }];
  const sourceAgent = {
    id: sessionId,
    status: options.running ? 'running' : 'idle',
    inbox: { nextStep: options.nextStep ?? [], nextTurn: options.nextTurn ?? [] },
    session: {
      surface: { nodes: [] },
      id: sessionId,
      header: { cwd: '/tmp/workspace', id: sessionId },
      seq: events.length,
      snapshotEvents: () => events,
      append: () => {},
    },
    ctx: { get: () => undefined, on: () => () => false },
    followup: () => {},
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
      if (name === 'agentPresets') return options.presets;
      if (name === 'sessionQuery') return { getListMetadata: () => ({ blank: options.blank }) };
      if (name === 'agents') {
        return {
          resume: async (opts: { resumeSessionId: string }) => {
            agentCalls.push(`resume:${opts.resumeSessionId}`);
            return { agent: sourceAgent, dispose: async () => {} } as unknown as AgentHandle;
          },
          create: async (opts: { sessionId: string }) => {
            agentCalls.push(`create:${opts.sessionId}`);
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
    sessions: { flush: async () => {}, get: () => undefined, list: () => [] },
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
  } as unknown as RuntimeState;
  adoptLegacyWindow(state);
  return {
    ctx,
    config: { batchDelayMs: 1 } as unknown as PluginConfig,
    state,
    logger: loggerStub(),
    pushed,
    agentCalls,
  };
}

const flush = (): Promise<void> => new Promise((resolve) => setTimeout(resolve, 0));

// resume-apply：缺 id 即拒绝（旧入口关闭）

test('resume-apply 缺 sessionId：拒绝 + 可见反馈 + 释放模态闩锁，绝不创建会话', async () => {
  const harness = makeHarness();
  handleAction(harness.ctx, harness.config, harness.state, harness.logger, {
    type: 'resume-apply', requestId: 'resume-1',
  } as TuiAction);
  await flush();
  assert.deepEqual(harness.agentCalls, [], '既不 resume 也不 create');
  assert.equal(harness.state.disposed, false);
  assert.equal(harness.state.restartBusy, false, '没有进入切换');
  const results = harness.pushed.filter((e) => e.kind === 'command_result');
  assert.equal(results.length, 1, '一条可见的拒绝反馈');
  assert.match((results[0]!.payload as { text: string }).text, /没有给出会话 id|no session id/);
  assert.equal(
    harness.pushed.filter((e) => e.kind === 'resume_complete').length,
    1,
    'resume_complete 仍要回：否则 Rust 的模态输入闩锁永不解开',
  );
  assert.equal(harness.pushed.filter((e) => e.kind === 'chat_start').length, 0);
});

test('resume-apply 空串 sessionId：同样按畸形载荷拒绝', async () => {
  const harness = makeHarness();
  handleAction(harness.ctx, harness.config, harness.state, harness.logger, {
    type: 'resume-apply', requestId: 'resume-1',
    sessionId: '',
  } as TuiAction);
  await flush();
  assert.deepEqual(harness.agentCalls, []);
  assert.equal(harness.pushed.filter((e) => e.kind === 'resume_complete').length, 1);
});


test('pick（带或不带 sessionId）都不再创建/恢复会话', async () => {
  for (const action of [{ type: 'pick' }, { type: 'pick', sessionId: 'session-other' }] as TuiAction[]) {
    const harness = makeHarness();
    handleAction(harness.ctx, harness.config, harness.state, harness.logger, action);
    await flush();
    assert.deepEqual(harness.agentCalls, [], `pick ${JSON.stringify(action)} 不得造会话`);
    assert.equal(harness.pushed.filter((e) => e.kind === 'chat_start').length, 0);
  }
});


test('/new 在没有待处理输入的草稿上：只给中性提示，零动作零文件', async () => {
  const harness = makeHarness({ blank: true, sessionEvents: [{ type: 'permission/preset' }, { type: 'command/run' }] });
  harness.state.callbacks = composeRuntimeCallbacks(harness.ctx, harness.config, harness.state, harness.logger);
  await newSessionFromCommand(harness.ctx, harness.config, harness.state, harness.logger);
  assert.deepEqual(harness.agentCalls, [], '空草稿 → 不新建（否则就是用户抱怨的空会话）');
  const results = harness.pushed.filter((e) => e.kind === 'command_result');
  assert.equal(results.length, 1);
  assert.match((results[0]!.payload as { text: string }).text, /已是空白会话/);
  assert.equal(harness.pushed.filter((e) => e.kind === 'session_reset').length, 0, '没有切换');
});

test('/new 在无回合但有待带入上下文时切入干净会话，未知也不报已是空白', async () => {
  for (const options of [{ blank: true, nextStep: [{ source: { kind: 'dsh-build' } }] }, {}]) {
    const h = makeHarness(options);
    h.state.callbacks = composeRuntimeCallbacks(h.ctx, h.config, h.state, h.logger);
    await newSessionFromCommand(h.ctx, h.config, h.state, h.logger);
    await flush();
    assert.equal(h.agentCalls.length, 1);
    assert.match(h.agentCalls[0]!, /^create:session-/);
    assert.equal(h.pushed.filter(event => event.kind === 'session_reset').length, 1);
  }
});

test('预设面板与提交都遵守宿主 blank、运行态和两条输入队列', async () => {
  const cases: [HarnessOptions, boolean][] = [
    [{ blank: true }, false],
    [{ blank: false }, true],
    [{}, true],
    [{ blank: true, running: true }, true],
    [{ blank: true, nextStep: [{}] }, true],
    [{ blank: true, nextTurn: [{}] }, true],
  ];
  for (const [options, locked] of cases) {
    const selected: string[] = [];
    const presets = {
      list: async () => [{ id: 'fixture' }], presetForSession: () => 'fixture',
      config: { selectedDefault: { get: () => undefined } },
      select: async (_agent: unknown, id: string) => { selected.push(id); },
    };
    const nextTurn = options.nextTurn ?? [];
    const h = makeHarness({ ...options, nextTurn, presets });
    const agent = windowOf(h.state)!.handle.agent;
    const window = h.state.deliveredWindow = { sessionId: agent.id, instance: windowOf(h.state)!.instance, generation: h.state.transitionCoordinator.generation };
    await pushAgentPreset(h.ctx, h.state, agent, 'picker');
    const payload = h.pushed.find(event => event.kind === 'agent_preset_picker')?.payload;
    assert.equal((payload as { defaultOnly: boolean }).defaultOnly, locked);
    const apply = () => applyAgentPreset(h.ctx, h.state, { type: 'agent-preset-apply', ...window, preset: 'fixture', scope: 'session',
      values: { draftSessions: [agent.id] } });
    apply();
    await windowOf(h.state)!.submitLane.whenIdle();
    assert.deepEqual(selected, locked ? [] : ['fixture']);
    if (locked) continue;
    selected.length = 0;
    const pending = windowOf(h.state)!.submissions.begin('image-loading', 1).finish!;
    apply();
    await windowOf(h.state)!.submitLane.whenIdle();
    assert.deepEqual(selected, [], 'unsettled work keeps the original preset context');
    pending({ acceptance: 'not-accepted' });
    windowOf(h.state)!.submitLane.enqueue(() => true, () => { nextTurn.push({}); }, error => assert.fail(String(error)));
    apply();
    await windowOf(h.state)!.submitLane.whenIdle();
    assert.deepEqual(selected, []);
  }
});

test('/new 在真会话上：新建目标并切入（复用 in-process 切换，不重启进程）', async () => {
  const harness = makeHarness({ blank: false, sessionEvents: [{ type: 'turn/start' }] });
  harness.state.callbacks = composeRuntimeCallbacks(harness.ctx, harness.config, harness.state, harness.logger);
  await newSessionFromCommand(harness.ctx, harness.config, harness.state, harness.logger);
  await flush();
  assert.equal(harness.agentCalls.length, 1, '恰好一次创建');
  assert.match(harness.agentCalls[0]!, /^create:session-/);
  assert.equal(harness.pushed.filter((e) => e.kind === 'session_reset').length, 1, '切入新会话');
  assert.ok(harness.pushed.some((e) => e.kind === 'chat_start'));
  assert.equal(
    (harness.pushed.find((e) => e.kind === 'session_reset')!.payload as { sessionSwitch?: boolean })
      .sessionSwitch,
    true,
    '带 sessionSwitch：Rust 换装 per-session composer 草稿',
  );
});

test('/new（N-V0 改写，S5b）：durable 回合未关账、status 已读 idle → 切换放行、源回合零 cancel', async () => {
  // 历史钉（V- → switch g2）的 改写：当年这个窗口
  // 是「/new 靠 idle 读数过守卫、切走 cancel 丢弃运行回合」的事故形态，守卫
  // 据 durable 边界拒绝。 保活切换落地后切走零 cancel（工作跨切换存续
  // 的），丢工作根因拆除，durable 臂随 退役：同一窗口 /new
  // 放行且源回合零 cancel。
  const harness = makeHarness({
    blank: false,
    sessionEvents: [
      { type: 'user/message' },
      { type: 'turn/start' },
      { type: 'step/start' },
      { type: 'assistant/message' },
      { type: 'step/end' },
    ],
  });
  let cancelled = 0;
  (harness.state.handle!.agent as unknown as { cancel: () => void }).cancel = () => {
    cancelled += 1;
  };
  harness.state.callbacks = composeRuntimeCallbacks(harness.ctx, harness.config, harness.state, harness.logger);
  await newSessionFromCommand(harness.ctx, harness.config, harness.state, harness.logger);
  await flush();
  assert.equal(cancelled, 0, '切走零 cancel —— 保活合同（durable 臂退役的前提）');
  assert.equal(harness.agentCalls.length, 1, '放行 → 恰一次创建');
  assert.match(harness.agentCalls[0]!, /^create:session-/);
  assert.equal(harness.pushed.filter((e) => e.kind === 'session_reset').length, 1, '切入新会话');
});

test('/new 与 /clear 各自注册、共享同一 handler（DSH 注册表无 alias）', async () => {
  const registry = new Map<string, { name: string; handler: () => unknown }>();
  const runtime: CommandRuntimeLike = {
    list: () => [...registry.values()] as never,
    register: (def) => {
      registry.set(def.name, def as never);
      return () => registry.delete(def.name);
    },
    async execute(_agent, line: string) {
      const name = line.trim().split(' ')[0]!.slice(1);
      const def = registry.get(name);
      if (def === undefined) return undefined;
      await def.handler();
      return { commandId: `cmd-${name}`, result: { kind: 'success' } } as never;
    },
  };
  let invoked = 0;
  const bridge = new CommandBridge(
    () => {},
    () => {},
    {
      displayPickerEvent: () => ({ seq: 0xffffffff, kind: 'display_picker', payload: {}, control: true }),
      statusPickerEvent: () => ({ seq: 0xffffffff, kind: 'status_picker', payload: {}, control: true }),
      screenModeEvent: () => ({ seq: 0xffffffff, kind: 'screen_mode', payload: {}, control: true }),
      expandEvent: () => ({ seq: 0xffffffff, kind: 'expand', payload: {}, control: true }),
      rewindPickerEvent: () => ({ seq: 0xffffffff, kind: 'rewind_picker', payload: {}, control: true }),
      modelPickerEvent: () => ({ seq: 0xffffffff, kind: 'model_picker', payload: {}, control: true }),
      permissionPickerEvent: () => ({ seq: 0xffffffff, kind: 'permission_picker', payload: {}, control: true }),
      newSession: () => {
        invoked += 1;
      },
    },
  );
  const agent = { id: 'agent-1' } as never;
  bridge.install({ commands: runtime, on: () => () => false }, agent);
  const names = runtime.list(agent).map((c) => c.name);
  assert.ok(names.includes('new') && names.includes('clear'), `两个 token 都要注册：${names.join(',')}`);
  // execute 返回不带 outcome 的 executed —— 结算空
  // text 的 command_result 会把宿主反馈（空草稿中性提示 / 正在切换）覆盖成
  // 裸 ✓。
  assert.deepEqual(await bridge.execute({ commands: runtime }, agent, '/new'), { kind: 'executed' });
  assert.deepEqual(await bridge.execute({ commands: runtime }, agent, '/clear'), { kind: 'executed' });
  assert.equal(invoked, 2, '两个别名命中同一 handler');
});

test('preset copy removes controls and never turns a malformed id into another write target', async () => {
  const presets = {
    list: async () => [
      { id: 'fixture', name: 'a\u202eb', description: 'c\u200bd', broken: 'token=hidden-fixture' },
      { id: 'fix\x9dture', name: 'other' },
    ],
    presetForSession: () => 'fixture', config: { selectedDefault: { get: () => undefined } },
  };
  const h = makeHarness({ blank: true, presets });
  const entry = windowOf(h.state)!;
  h.state.deliveredWindow = { sessionId: entry.handle.agent.id, instance: entry.instance, generation: h.state.transitionCoordinator.generation };
  await pushAgentPreset(h.ctx, h.state, entry.handle.agent, 'picker');
  const picker = h.pushed.find(event => event.kind === 'agent_preset_picker')!.payload as { rows: { id: string }[] };
  assert.deepEqual(picker.rows.map(row => row.id), ['fixture']);
  assert.doesNotMatch(JSON.stringify(h.pushed), /[\u202e\u200b\x9d]|hidden-fixture/);
});
