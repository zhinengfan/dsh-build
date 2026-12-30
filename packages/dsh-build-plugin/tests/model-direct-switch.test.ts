/**
 * acceptance（model-direct-switch-flat-list）：
 * - `/model <name> [effort]` 直切只接受目录内的 id。effort 按精确
 *   provider/model 枚举校验，非法整条拒绝并提示可用档位；>2 词给用法提示。
 * - `/effort [档位]`：无参进 effort 子阶段（当前模型非 reasoning 给中性
 *   提示）；带参原地改（校验同直切）。
 * - `/model` 无参推扁平列表（全目录条目 + provider 元数据 + revision +
 *   current；空目录/服务缺失给 command_result 不开浮层）。
 * - 回执区分当前对话的切换结果与默认设置的保存结果。
 *
 * 同名 id 跨 provider：当前 provider 命中优先；当前无命中而多个其它
 *   provider 命中 → 歧义拒绝（列候选）；唯一其它命中才用之；单 provider
 *   listModels 抛错不中断遍历。
 * `model-pick-model` 携带面板 revision：旧代际不链入不应用，链入载荷
 *   沿用动作 revision。
 * 直切/`/effort`/链入三入口 await 前捕获所有权（agent + ref）：
 *   deferred promise 期间 rebind → 旧命令零副作用。
 * saveSelection 拒绝时提示检查写入权限，当前会话不回滚。
 *
 * 目录扫描完整性：任一 provider listModels 抛错 → 扫描不完整记账，
 *   「恰一个其它可见命中」不再直接路由，改为可重试拒绝（新键
 *   `model.catalog_incomplete`）。当前提供方有匹配时仍可选择。
 * `model.capability_unavailable` fail-closed 分支补测：
 *   `/model <name> <effort>`、`model-pick-model`（revision 相符）、
 *   `/effort` 三入口在 resolveModelInfo 缺失/抛错时均可见拒绝、零副作用。
 *
 * 合同：`docs/Reference/settings.md` 1/2/4。
 */
import { test } from 'node:test';
import assert from 'node:assert/strict';
import type { Context, Logger } from '@deepseek-ai/cordis';
import type { AgentHandle } from '@deepseek-ai/dsh-agent';

import { CommandBridge } from '../src/commands.js';
import type { ModelSwitchOutcome } from '../src/commands.js';
import { applyModelSelection, runEffortCommand, runModelDirectSwitch } from '../src/actions.js';
import { buildModelPickerFlatEvent } from '../src/pickers.js';
import { handleAction } from '../src/index.js';
import type { RuntimeState } from '../src/index.js';
import { setUiLocale, t, uiLocale } from '../src/i18n.js';
import { SubmitLane } from '../src/runtime/submit-lane.js';
import { AgentTransitionCoordinator } from '../src/runtime/agent-transition.js';
import { SubmissionQueueProjection } from '../src/runtime/submission-queue.js';
import type { PresentationEvent } from '../src/types.js';
import { adoptLegacyWindow, bindTestWindow, windowOf, activeModelSelectionOf, ModelFixture } from './helpers/window.js';
import { modelRequest } from './helpers/model-picker.js';

function loggerStub(): Logger {
  return { info: () => {}, warn: () => {}, error: () => {}, debug: () => {} } as unknown as Logger;
}

function makeNative(): { pushed: PresentationEvent[]; native: { pushEvents(e: PresentationEvent[]): void } } {
  const pushed: PresentationEvent[] = [];
  const native = {
    pushEvents: (events: PresentationEvent[]) => {
      for (const e of events) pushed.push(e);
    },
  };
  return { pushed, native };
}

function makeState(opts: { ref: ModelFixture; revision?: number }): {
  state: RuntimeState;
  pushed: PresentationEvent[];
} {
  const { pushed, native } = makeNative();
  const state: RuntimeState = {
    disposed: false,
    activeSessionId: null,
    inputStopped: false,
    resyncRequested: false,
    sessions: null,
    session: null,
    handle: { agent: { followup: () => {}, id: 'agent-1' } } as unknown as AgentHandle,
    native: native as unknown as RuntimeState['native'],
    batcher: null,
    disposeListener: null,
    disposeVisibilityWatch: null,
    approvalAnswerer: null,
    questionBridge: null,
    commandBridge: null,
    disposeCommands: null,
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
    thinkingDefault: 'auto',
    thinkingRevision: 0,
    thinkingSetting: null,
    recomputeConfigs: null,
    restartBusy: false,
    inputLockRequestId: null,
    tuiReady: true,
    modelCatalogRevision: opts.revision ?? 0,
    permissionCatalogRevision: 0,
    lastSeq: -1,
    snapshotBuilder: null,
    disposeSnapshotTimer: null,
    submitLane: new SubmitLane(),
    queueProjection: new SubmissionQueueProjection(),
    transitionCoordinator: new AgentTransitionCoordinator(),
    deliveredWindow: null,
    workSurfaces: null,
  };
  adoptLegacyWindow(state);
  bindTestWindow(state, { modelSelection: opts.ref });
  return { state, pushed };
}

const listing = {
  listProviders: () => [{ id: 'p' }, { id: 'deepseek-official' }],
  listModels: async (provider: string) =>
    (provider === 'p' ? ['reasoner', 'text-model'] : ['deepseek-reasoner', 'deepseek-chat']).map(id => ({ provider, id })),
};

function llmCtx(overrides: Record<string, unknown>): Context {
  if (overrides.llm) overrides = { ...overrides, llm: { ...listing, ...overrides.llm } };
  return { get: (key: string): unknown => overrides[key] } as unknown as Context;
}

// Open against a healthy directory before delaying or breaking the subsequent Enter lookup.
const readyCatalog = () => llmCtx({ llm: { resolveModelInfo: async () => ({}) } });

const tick = () => new Promise((r) => setTimeout(r, 10));

/** 标准两 provider 目录 + 能力面。 */
function catalogCtx(extra: Record<string, unknown> = {}): Context {
  return llmCtx({
    llm: {
      listProviders: () => [{ id: 'deepseek-official', name: 'DeepSeek' }, { id: 'a-demo', name: 'A-Demo' }],
      listModels: async (p: string) =>
        p === 'deepseek-official'
          ? [
              { provider: p, id: 'deepseek-chat', name: 'Chat' },
              { provider: p, id: 'deepseek-reasoner', name: 'Reasoner' },
            ]
          : [{ provider: p, id: 'a-demo-3.0-flash', name: 'A-Demo Flash' }],
      resolveModelInfo: async (_p: string, m: string) =>
        m === 'deepseek-reasoner'
          ? { reasoning: { efforts: [{ id: 'low' }, { id: 'medium' }, { id: 'high' }], defaultEffort: 'medium' } }
          : { reasoning: { efforts: [] } },
      resolveCallConfig: async (c: { provider: string; model: string; reasoningEffort?: string }) => c,
      ...extra,
    },
  });
}

test('/model <name>：目录命中 → 目录 provider 直切应用', async () => {
  const { state } = makeState({ ref: { current: { provider: 'a-demo', model: 'a-demo-3.0-flash' }, assembled: undefined }, revision: 4 });
  const result = await runModelDirectSwitch(catalogCtx(), state, loggerStub(), 'deepseek-chat', undefined);
  await tick();

  assert.equal(result.status, 'applied', '直切受理（反馈走 lane command_result）');
  assert.equal(activeModelSelectionOf(state)?.provider, 'deepseek-official', 'provider 取自目录条目');
  assert.equal(activeModelSelectionOf(state)?.model, 'deepseek-chat');
});

test('/model <name>：目录外 id 拒绝且保留当前选择', async () => {
  const { state } = makeState({ ref: { current: { provider: 'a-demo', model: 'a-demo-3.0-flash' }, assembled: undefined }, revision: 4 });
  const result = await runModelDirectSwitch(catalogCtx(), state, loggerStub(), 'not-in-catalog', undefined);
  await tick();

  assert.equal(result.status, 'rejected');
  assert.equal(result.text, t('model.removed', { model: 'not-in-catalog' }));
  assert.equal(activeModelSelectionOf(state)?.model, 'a-demo-3.0-flash');
});

test('/model <name> <effort>：合法档位同时设 effort；非法整条拒绝并提示可用档位', async () => {
  const { state } = makeState({ ref: { current: { provider: 'a-demo', model: 'a-demo-3.0-flash' }, assembled: undefined }, revision: 4 });
  const ctx = catalogCtx();

  const ok = await runModelDirectSwitch(ctx, state, loggerStub(), 'deepseek-reasoner', 'high');
  await tick();
  assert.equal(ok.status, 'applied');
  assert.equal(activeModelSelectionOf(state)?.reasoningEffort, 'high', '合法 effort 随路由应用');

  const bad = await runModelDirectSwitch(ctx, state, loggerStub(), 'deepseek-reasoner', 'turbo');
  await tick();
  assert.equal(bad.status, 'rejected', '非法 effort 整条拒绝');
  assert.equal(bad.status === 'rejected' ? bad.outcome : undefined, 'error');
  assert.match(bad.status === 'rejected' ? bad.text : '', /turbo/, '拒绝文案回显请求的档位');
  assert.match(bad.status === 'rejected' ? bad.text : '', /low, medium, high/, '提示该模型可用档位');
  assert.equal(activeModelSelectionOf(state)?.model, 'deepseek-reasoner', '拒绝不改 ref');
  assert.equal(activeModelSelectionOf(state)?.reasoningEffort, 'high', '拒绝不碰 effort');
});

test('/model <name>：目录外且无当前 provider 可沿用 → 拒绝（无路由可下达）', async () => {
  const { state } = makeState({ ref: { current: undefined, assembled: undefined } as never, revision: 0 });
  const ctx = catalogCtx();

  const noProvider = await runModelDirectSwitch(ctx, state, loggerStub(), 'not-in-catalog', undefined);
  assert.equal(noProvider.status, 'rejected');
  assert.match(noProvider.status === 'rejected' ? noProvider.text : '', /not-in-catalog/);

  // 目录命中不依赖当前 selection（无 ref 也可直切目录内模型）。
  const listed = await runModelDirectSwitch(ctx, state, loggerStub(), 'a-demo-3.0-flash', undefined);
  await tick();
  assert.equal(listed.status, 'applied');
  assert.equal(activeModelSelectionOf(state)?.provider, 'a-demo');
});

test('/effort 无参：reasoning 当前模型 → effort 子阶段载荷；非 reasoning → 中性提示', async context => {
  const locale = uiLocale();
  context.after(() => setUiLocale(locale));
  setUiLocale('en');
  const reasoningState = makeState({ ref: { current: { provider: 'deepseek-official', model: 'deepseek-reasoner', reasoningEffort: 'low' }, assembled: undefined }, revision: 2 });
  const ok = await runEffortCommand(catalogCtx(), reasoningState.state, loggerStub(), undefined);
  assert.equal(ok.status, 'applied', '浮层即反馈，applied 臂结算空手');
  const pickerEv = reasoningState.pushed.find((e) => e.kind === 'model_picker');
  assert.equal((pickerEv?.payload as { stage: string }).stage, 'reasoning', '无参 → effort 子阶段');
  assert.equal((pickerEv?.payload as { provider: string }).provider, 'deepseek-official');
  assert.equal((pickerEv?.payload as { model: string }).model, 'deepseek-reasoner');

  const textState = makeState({ ref: { current: { provider: 'deepseek-official', model: 'deepseek-chat' }, assembled: undefined }, revision: 2 });
  const neutral = await runEffortCommand(catalogCtx(), textState.state, loggerStub(), undefined);
  assert.equal(neutral.status, 'rejected');
  assert.equal(neutral.status === 'rejected' ? neutral.outcome : 'present', undefined, '非 reasoning 给中性提示（无 outcome 前缀）');
  assert.equal(neutral.status === 'rejected' ? neutral.text : '', 'This model has no adjustable reasoning effort');
});

test('/effort <档位>：合法原地改；非法拒绝并提示档位', async () => {
  const { state } = makeState({ ref: { current: { provider: 'deepseek-official', model: 'deepseek-reasoner', reasoningEffort: 'low' }, assembled: undefined }, revision: 6 });
  const ctx = catalogCtx();

  const ok = await runEffortCommand(ctx, state, loggerStub(), 'medium');
  await tick();
  assert.equal(ok.status, 'applied');
  assert.equal(activeModelSelectionOf(state)?.provider, 'deepseek-official', 'provider/model 不变');
  assert.equal(activeModelSelectionOf(state)?.model, 'deepseek-reasoner');
  assert.equal(activeModelSelectionOf(state)?.reasoningEffort, 'medium', 'effort 原地改');

  const bad = await runEffortCommand(ctx, state, loggerStub(), 'nope');
  assert.equal(bad.status, 'rejected');
  assert.equal(bad.status === 'rejected' ? bad.outcome : undefined, 'error');
  assert.match(bad.status === 'rejected' ? bad.text : '', /low, medium, high/);
});

test('model list checks provider-native credentials while preserving explicit-reference adapters', async () => {
  const { state } = makeState({
    ref: { current: { provider: 'ambient', model: 'usable' }, assembled: undefined },
    revision: 1,
  });
  const routes = ['missing', 'ambient', 'oauth', 'named'].map(provider => ({
    provider,
    settingsNs: 'llm-pi-ai',
    settingsPath: ['providers', provider],
    nativeAuth: { env: [`${provider.toUpperCase()}_KEY`], oauth: provider === 'oauth' },
  }));
  const checkedRecords: string[] = [];
  const ctx = llmCtx({
    llm: {
      listProviders: () => routes.map(route => ({ id: route.provider })),
      listConfigurableProviders: () => routes,
      listModels: async (provider: string) => [{ provider, id: 'usable', name: provider }],
    },
    settings: { describe: () => [{ ns: 'llm-pi-ai', value: { providers: { named: { apiKeyEnv: 'NAMED_KEY' } } } }] },
    credentials: {
      describe: async (ref: string) => ({ configured: ref === 'AMBIENT_KEY' }),
      describeRecord: async (key: string) => { checkedRecords.push(key); return { configured: true }; },
    },
  });
  const event = await buildModelPickerFlatEvent(ctx, state);
  assert.ok(event);
  assert.equal(event.kind, 'model_picker');
  assert.deepEqual((event.payload as { models: { provider: string }[] }).models.map(row => row.provider),
    ['ambient', 'oauth', 'named']);
  assert.deepEqual(checkedRecords, ['llm-pi-ai/oauth']);
});

test('/model 无参：buildModelPickerFlatEvent 推全目录扁平载荷（provider 元数据 + revision + current）', async () => {
  const { state } = makeState({ ref: { current: { provider: 'a-demo', model: 'a-demo-3.0-flash' }, assembled: undefined }, revision: 0 });
  const ev = await buildModelPickerFlatEvent(catalogCtx(), state);

  assert.ok(ev);
  assert.equal(ev.kind, 'model_picker');
  const payload = ev.payload as { stage: string; revision: number; models: { provider: string; id: string }[]; current: { model: string } };
  assert.equal(payload.stage, 'flat');
  assert.equal(payload.revision, 1, 'catalog revision 自增');
  assert.equal(payload.models.length, 3, '全目录条目');
  assert.ok(payload.models.every((m) => typeof m.provider === 'string'), '每条目带 provider 元数据');
  assert.deepEqual(
    payload.models.map((m) => `${m.provider}/${m.id}`).sort(),
    ['a-demo/a-demo-3.0-flash', 'deepseek-official/deepseek-chat', 'deepseek-official/deepseek-reasoner'],
  );
  assert.equal(payload.current.model, 'a-demo-3.0-flash', 'current 从持久 ref 读');
});

test('/model 无参：listModels 失败 → command_result，不开浮层', async () => {
  const { state } = makeState({ ref: { current: undefined, assembled: undefined } as never, revision: 0 });
  const ev = await buildModelPickerFlatEvent(
    llmCtx({ llm: { listProviders: () => [{ id: 'p', name: 'P' }], listModels: async () => { throw new Error('boom'); } } }),
    state,
  );
  assert.ok(ev);
  assert.equal(ev.kind, 'command_result', '失败反馈不开浮层');
  assert.equal((ev.payload as { text: string }).text, t('model.capability_unavailable'));
  assert.equal(state.modelCatalogRevision, 1, 'revision 仍自增（旧 apply 作废）');
});

test('/model 无参：空目录 → 中性提示不开浮层；llm 服务缺失 → 不可用错误', async () => {
  const empty = makeState({ ref: { current: undefined, assembled: undefined } as never, revision: 0 });
  const emptyEv = await buildModelPickerFlatEvent(
    llmCtx({ llm: { listProviders: () => [{ id: 'p', name: 'P' }], listModels: async () => [] } }),
    empty.state,
  );
  assert.ok(emptyEv);
  assert.equal(emptyEv.kind, 'command_result');
  assert.equal((emptyEv.payload as { text: string }).text, t('model.catalog_empty'));

  const missing = makeState({ ref: { current: undefined, assembled: undefined } as never, revision: 0 });
  const missingEv = await buildModelPickerFlatEvent(llmCtx({}), missing.state);
  assert.ok(missingEv);
  assert.equal(missingEv.kind, 'command_result');
  assert.equal((missingEv.payload as { text: string }).text, t('model.unavailable'));
});

test('bridge：/model 两词解析 → 直切回调；>2 词 → 用法错误；无参 → 扁平 picker', async () => {
  const pushed: PresentationEvent[] = [];
  const outcomes: Array<{ name: string; effort: string | undefined }> = [];
  let pickerOpens = 0;
  const bridge = new CommandBridge(
    (e) => pushed.push(e),
    () => {},
    {
      displayPickerEvent: () => ({ seq: 0, kind: 'display_picker', payload: {}, control: true }),
      statusPickerEvent: () => ({ seq: 0, kind: 'status_picker', payload: {}, control: true }),
      screenModeEvent: () => ({ seq: 0, kind: 'screen_mode', payload: { mode: 'minimal' }, control: true }),
      expandEvent: () => ({ seq: 0, kind: 'expand', payload: {}, control: true }),
      rewindPickerEvent: () => ({ seq: 0, kind: 'rewind_picker', payload: {}, control: true }),
      modelPickerEvent: () => {
        pickerOpens += 1;
        return { seq: 0, kind: 'model_picker', payload: { stage: 'flat' }, control: true };
      },
      permissionPickerEvent: () => ({ seq: 0, kind: 'permission_picker', payload: {}, control: true }),
      modelDirectSwitch: async (name, effort): Promise<ModelSwitchOutcome> => {
        outcomes.push({ name, effort });
        return { status: 'applied' };
      },
      effortCommand: async (): Promise<ModelSwitchOutcome> => ({ status: 'applied' }),
    },
  );
  const registry = new Map<string, { name: string; handler: () => { kind: 'success' | 'error'; text?: string } | Promise<{ kind: 'success' | 'error'; text?: string }> }>();
  const agent = { id: 'agent-1' } as never;
  const runtime = {
    list: () => [...registry.values()],
    register: (def: { name: string; handler: () => { kind: 'success' | 'error'; text?: string } | Promise<{ kind: 'success' | 'error'; text?: string }> }) => {
      registry.set(def.name, def);
      return () => registry.delete(def.name);
    },
    execute: async (_a: unknown, line: string) => {
      const name = line.trim().split(' ')[0]!.slice(1);
      const def = registry.get(name);
      return def ? { commandId: `cmd-${name}`, result: await def.handler() } : undefined;
    },
  } as never;
  bridge.install({ commands: runtime, on: () => () => false }, agent);

  // 带参直切：两词解析（name + effort）。
  const withArgs = await bridge.execute({ commands: runtime }, agent, '/model deepseek-chat high');
  assert.equal(withArgs.kind, 'executed');
  assert.deepEqual(outcomes, [{ name: 'deepseek-chat', effort: 'high' }]);
  assert.equal(
    withArgs.kind === 'executed' && 'text' in withArgs ? withArgs.text : undefined,
    undefined,
    'applied 臂结算空手',
  );

  // 单词直切（effort 缺省 undefined）。
  await bridge.execute({ commands: runtime }, agent, '/model deepseek-chat');
  assert.deepEqual(outcomes[1], { name: 'deepseek-chat', effort: undefined });

  // >2 词 → 用法错误，不触直切。
  const tooMany = await bridge.execute({ commands: runtime }, agent, '/model a b c');
  assert.equal(tooMany.kind === 'executed' && 'outcome' in tooMany ? tooMany.outcome : undefined, 'error');
  assert.match(tooMany.kind === 'executed' && 'text' in tooMany ? tooMany.text ?? '' : '', /用法|Usage/);
  assert.equal(outcomes.length, 2, '用法错误不进直切回调');

  // 无参 fall through 官方 handler → 扁平 picker。
  const bare = await bridge.execute({ commands: runtime }, agent, '/model');
  assert.equal(bare.kind, 'executed');
  assert.equal(pickerOpens, 1, '无参开扁平列表');
});

test('bridge：/effort 全形态拦截（无参 undefined、带参原文）', async () => {
  const pushed: PresentationEvent[] = [];
  const calls: Array<string | undefined> = [];
  const bridge = new CommandBridge(
    (e) => pushed.push(e),
    () => {},
    {
      displayPickerEvent: () => ({ seq: 0, kind: 'display_picker', payload: {}, control: true }),
      statusPickerEvent: () => ({ seq: 0, kind: 'status_picker', payload: {}, control: true }),
      screenModeEvent: () => ({ seq: 0, kind: 'screen_mode', payload: { mode: 'minimal' }, control: true }),
      expandEvent: () => ({ seq: 0, kind: 'expand', payload: {}, control: true }),
      rewindPickerEvent: () => ({ seq: 0, kind: 'rewind_picker', payload: {}, control: true }),
      modelPickerEvent: () => ({ seq: 0, kind: 'model_picker', payload: {}, control: true }),
      permissionPickerEvent: () => ({ seq: 0, kind: 'permission_picker', payload: {}, control: true }),
      effortCommand: async (arg): Promise<ModelSwitchOutcome> => {
        calls.push(arg);
        return arg === undefined ? { status: 'applied' } : { status: 'rejected', text: 'nope', outcome: 'error' };
      },
    },
  );
  const registry = new Map<string, { name: string; handler: () => { kind: 'success' | 'error'; text?: string } | Promise<{ kind: 'success' | 'error'; text?: string }> }>();
  const agent = { id: 'agent-1' } as never;
  const runtime = {
    list: () => [...registry.values()],
    register: (def: { name: string; handler: () => { kind: 'success' | 'error'; text?: string } | Promise<{ kind: 'success' | 'error'; text?: string }> }) => {
      registry.set(def.name, def);
      return () => registry.delete(def.name);
    },
    execute: async (_a: unknown, line: string) => {
      const name = line.trim().split(' ')[0]!.slice(1);
      const def = registry.get(name);
      return def ? { commandId: `cmd-${name}`, result: await def.handler() } : undefined;
    },
  } as never;
  bridge.install({ commands: runtime, on: () => () => false }, agent);

  const bare = await bridge.execute({ commands: runtime }, agent, '/effort');
  assert.equal(bare.kind, 'executed');
  assert.deepEqual(calls, [undefined], '无参 → undefined（开 effort 子阶段）');

  const withArg = await bridge.execute({ commands: runtime }, agent, '/effort high');
  assert.deepEqual(calls, [undefined, 'high']);
  assert.equal(withArg.kind === 'executed' && 'outcome' in withArg ? withArg.outcome : undefined, 'error', 'rejected 臂带 outcome 结算');
  assert.equal(withArg.kind === 'executed' && 'text' in withArg ? withArg.text : '', 'nope');
});

test('Auto stays unset when call validation materializes a default effort', async () => {
  const { state, pushed } = makeState({
    ref: { current: { provider: 'deepseek-official', model: 'deepseek-reasoner', reasoningEffort: 'low' } },
    revision: 3,
  });
  const saved: unknown[] = [];
  let resolveSave!: () => void;
  const waitForSave = new Promise<void>((resolve) => { resolveSave = resolve; });
  const agentDefaultModel = {
    saveSelection: (selection: unknown) => { saved.push(selection); return waitForSave; },
    currentSelection: () => saved[0],
  };
  const ctx = llmCtx({
    llm: {
      ...catalogCtx().get('llm'),
      resolveCallConfig: async (route: { provider: string; model: string }) => ({ ...route, reasoningEffort: 'medium' }),
    },
    agentDefaultModel,
    configEditor: { configuration: () => [{
      entry: { options: { id: 'agent-default-model' } },
      inherited: { provider: 'deepseek-official', model: 'deepseek-reasoner', reasoningEffort: 'low' },
      override: saved[0],
    }] },
  });
  handleAction(ctx, {} as never, state, loggerStub(), {
    type: 'model-apply', scope: 'profile', provider: 'deepseek-official', model: 'deepseek-reasoner', ...await modelRequest(ctx, state),
  });
  await state.submitLane.whenIdle();
  await tick();

  const auto = { provider: 'deepseek-official', model: 'deepseek-reasoner' };
  assert.deepEqual(activeModelSelectionOf(state), auto, 'session selection follows the adapter default');
  assert.deepEqual(saved, [auto], 'future sessions also follow the adapter default');
  assert.equal(pushed.some((event) => event.kind === 'command_result'), false, 'save is still pending');
  resolveSave();
  await tick();
  const result = pushed.find((event) => event.kind === 'command_result')?.payload as { text?: string };
  assert.match(result.text ?? '', /deepseek-official\/deepseek-reasoner/);
  assert.match(result.text ?? '', /set it as the default|已设为默认/);
  assert.doesNotMatch(result.text ?? '', /medium/);
});

test('model-apply 回归：effort 子阶段确认仍写 ref + saveSelection（既有语义不破）', async () => {
  setUiLocale('zh');
  const saved: unknown[] = [];
  const { state, pushed } = makeState({ ref: { current: { provider: 'deepseek-official', model: 'deepseek-chat' }, assembled: undefined }, revision: 9 });
  const ctx = llmCtx({
    llm: catalogCtx().get('llm'),
    agentDefaultModel: { saveSelection: (s: unknown) => saved.push(s) },
  });
  handleAction(ctx, {} as never, state, loggerStub(), {
    type: 'model-apply', scope: 'profile',
    provider: 'deepseek-official',
    model: 'deepseek-reasoner',
    reasoningEffort: 'medium',
    ...await modelRequest(ctx, state),
  });
  await tick();
  assert.equal(activeModelSelectionOf(state)?.model, 'deepseek-reasoner');
  assert.equal(activeModelSelectionOf(state)?.reasoningEffort, 'medium');
  assert.equal(saved.length, 1, 'saveSelection 仍被调用');
  assert.ok(pushed.some((e) => e.kind === 'model_detail'), 'model_detail 仍推送');
  assert.ok(
    pushed.some((e) => e.kind === 'command_result' && (e.payload as { text: string }).text.includes('未能确认默认设置已保存')),
    '未落盘的调用与成功切换分别显示',
  );
});


test('M1：同名 id 跨 provider——当前 provider 命中优先，不被枚举顺序夺路由', async () => {
  // aaa 先枚举且也有 shared-id；当前 provider 是 bbb → 必须落 bbb。
  const { state } = makeState({ ref: { current: { provider: 'bbb', model: 'other' }, assembled: undefined }, revision: 4 });
  const ctx = llmCtx({
    llm: {
      listProviders: () => [{ id: 'aaa' }, { id: 'bbb' }],
      listModels: async (p: string) => [{ provider: p, id: 'shared-id', name: 'Shared' }],
      resolveModelInfo: async () => ({}),
      resolveCallConfig: async (c: { provider: string; model: string }) => c,
    },
  });
  const result = await runModelDirectSwitch(ctx, state, loggerStub(), 'shared-id', undefined);
  await tick();

  assert.equal(result.status, 'applied');
  assert.equal(activeModelSelectionOf(state)?.provider, 'bbb', '当前 provider 的同 id 优先于首个枚举命中');
  assert.equal(activeModelSelectionOf(state)?.model, 'shared-id');
});

test('M1：当前 provider 无命中而多个其它 provider 命中 → 歧义拒绝并列候选', async () => {
  const { state } = makeState({ ref: { current: { provider: 'zzz', model: 'x' }, assembled: undefined }, revision: 4 });
  const ctx = llmCtx({
    llm: {
      listProviders: () => [{ id: 'aaa' }, { id: 'ccc' }],
      listModels: async (p: string) => [{ provider: p, id: 'shared-id', name: 'Shared' }],
    },
  });
  const result = await runModelDirectSwitch(ctx, state, loggerStub(), 'shared-id', undefined);

  assert.equal(result.status, 'rejected', '歧义时不猜枚举顺序');
  assert.equal(result.status === 'rejected' ? result.outcome : undefined, 'error');
  const text = result.status === 'rejected' ? result.text : '';
  assert.match(text, /shared-id/);
  assert.match(text, /aaa\/shared-id/, '候选 provider/id 逐一列出');
  assert.match(text, /ccc\/shared-id/);
  assert.match(text, /\/model/, '提示用列表选择');
  assert.equal(activeModelSelectionOf(state)?.provider, 'zzz', '拒绝不写 ref');
});

test('M1/XF-B F3：前段 provider 抛错（扫描不完整）+ 恰一个其它可见命中 → 可重试拒绝，不凭不完整证据路由', async () => {
  // 旧合同（唯一可见命中直接路由）在 X/ 翻转：被跳过的 provider 可能
  // 正是归属所在或藏着第二候选，「唯一」只剩可见证据 → fail-closed 拒绝。
  const saved: unknown[] = [];
  const { state } = makeState({ ref: { current: { provider: 'zzz', model: 'x' }, assembled: undefined }, revision: 4 });
  const ctx = llmCtx({
    llm: {
      listProviders: () => [{ id: 'throws' }, { id: 'a-demo' }],
      listModels: async (p: string) => {
        if (p === 'throws') throw new Error('catalog boom');
        return [{ provider: p, id: 'target-id', name: 'T' }];
      },
      resolveCallConfig: async (c: { provider: string; model: string }) => c,
    },
    agentDefaultModel: { saveSelection: (s: unknown) => saved.push(s) },
  });
  const result = await runModelDirectSwitch(ctx, state, loggerStub(), 'target-id', undefined);

  assert.equal(result.status, 'rejected', '扫描不完整时唯一可见命中不作数');
  assert.equal(result.status === 'rejected' ? result.outcome : undefined, 'error');
  assert.equal(
    result.status === 'rejected' ? result.text : '',
    t('model.catalog_incomplete', { name: 'target-id' }),
    '新键 model.catalog_incomplete（不复用断言复数的 model.ambiguous）',
  );
  assert.equal(activeModelSelectionOf(state)?.provider, 'zzz', '拒绝不换路由（ref 不动）');
  assert.equal(activeModelSelectionOf(state)?.model, 'x');
  assert.equal(saved.length, 0, '拒绝不保存');
});

test('M2：model-pick-model 旧 revision → 不链入不应用，给过期错误卡', async () => {
  setUiLocale('zh');
  const { state, pushed } = makeState({ ref: { current: { provider: 'a-demo', model: 'a-demo-3.0-flash' }, assembled: undefined }, revision: 6 });
  let capabilityReads = 0;
  const ctx = llmCtx({
    llm: {
      resolveModelInfo: async () => {
        capabilityReads += 1;
        return { reasoning: { efforts: [{ id: 'low' }] } };
      },
      resolveCallConfig: async (c: { provider: string; model: string }) => c,
    },
  });

  // reasoning 模型 + 旧面板 revision：收到即拒绝（capability 不查），不链入。
  const first = await modelRequest(readyCatalog(), state);
  handleAction(ctx, {} as never, state, loggerStub(), {
    type: 'model-pick-model', provider: 'p', model: 'reasoner', ...first, revision: first.revision - 1,
  });
  await tick();
  assert.equal(capabilityReads, 0, '代际不符不发起 capability 查询');
  const expired = pushed.find((e) => e.kind === 'model_picker' && (e.payload as { stage: string }).stage === 'failed');
  assert.match(expired ? (expired.payload as { text: string }).text : '', /过期|expired/, '过期错误卡');

  // 查询窗口内目录代际变更（adapters-updated 夹在 Enter 与 capability 完成
  // 之间）：查询后核对仍拒，不应用。
  const st2 = makeState({ ref: { current: { provider: 'a-demo', model: 'a-demo-3.0-flash' }, assembled: undefined }, revision: 6 });
  let release!: () => void;
  const gate = new Promise<void>((r) => { release = r; });
  const gatedCtx = llmCtx({
    llm: {
      resolveModelInfo: async () => {
        await gate;
        return { reasoning: { efforts: [] } };
      },
      resolveCallConfig: async (c: { provider: string; model: string }) => c,
    },
  });
  handleAction(gatedCtx, {} as never, st2.state, loggerStub(), {
    type: 'model-pick-model', provider: 'p', model: 'text-model', ...await modelRequest(readyCatalog(), st2.state),
  });
  st2.state.modelCatalogRevision++;
  release();
  await tick();
  assert.equal(activeModelSelectionOf(st2.state)?.model, 'a-demo-3.0-flash', '查询窗口内目录已变化 → 不应用');
  assert.ok(
    st2.pushed.some((e) => e.kind === 'model_picker' && (e.payload as { stage: string }).stage === 'failed' && /过期|expired/.test((e.payload as { text: string }).text)),
    '查询后的代际核对给过期卡',
  );
});

test('M2：链入载荷沿用动作 revision（不自赋最新）', async () => {
  const { state, pushed } = makeState({ ref: { current: { provider: 'a-demo', model: 'a-demo-3.0-flash' }, assembled: undefined }, revision: 7 });
  const ctx = llmCtx({
    llm: { resolveModelInfo: async () => ({ reasoning: { efforts: [{ id: 'low', name: 'Low' }], defaultEffort: 'low' } }) },
  });
  const request = await modelRequest(ctx, state);
  handleAction(ctx, {} as never, state, loggerStub(), { type: 'model-pick-model', provider: 'p', model: 'reasoner', ...request });
  await tick();
  const ev = pushed.find((e) => e.kind === 'model_picker');
  assert.equal(ev ? (ev.payload as { stage: string }).stage : undefined, 'reasoning', '代际相符 → 链入');
  assert.equal(ev ? (ev.payload as { revision: number }).revision : undefined, request.revision, '载荷 revision = 动作带来的面板 revision');
});


function rebindToNewSession(state: RuntimeState): void {
  // 模拟 rebind：新 agent + 新持久 ref（createOrResumeAgent 在切换时两者都换）。
  bindTestWindow(state, { handle: { agent: { followup: () => {}, id: 'agent-2' } } as unknown as RuntimeState['handle'] });
  bindTestWindow(state, { modelSelection: { current: { provider: 'new-owner', model: 'new-model' }, assembled: undefined } });
}

test('M3：链入查询 deferred 期间 rebind → 不向新会话推浮层/错误卡', async () => {
  const { state, pushed } = makeState({ ref: { current: { provider: 'a-demo', model: 'a-demo-3.0-flash' }, assembled: undefined }, revision: 2 });
  const oldModel = state.handle!.agent.model;
  let release!: () => void;
  const gate = new Promise<void>((r) => { release = r; });
  const ctx = llmCtx({
    llm: {
      resolveModelInfo: async () => {
        await gate;
        return { reasoning: { efforts: [{ id: 'low', name: 'Low' }] } };
      },
    },
  });
  handleAction(ctx, {} as never, state, loggerStub(), {
    type: 'model-pick-model', provider: 'p', model: 'reasoner', ...await modelRequest(readyCatalog(), state),
  });
  rebindToNewSession(state);
  release();
  await tick();

  assert.ok(!pushed.some((e) => e.kind === 'model_picker'), '不向新会话推 effort 子阶段');
  assert.ok(!pushed.some((e) => e.kind === 'command_result'), '不向新会话推任何反馈卡');
  assert.equal(oldModel.current()?.provider, 'a-demo', '旧 ref 零写入');
});

test('M3：直切目录查询 deferred 期间 rebind → 旧命令零副作用', async () => {
  const { state, pushed } = makeState({ ref: { current: { provider: 'a-demo', model: 'a-demo-3.0-flash' }, assembled: undefined }, revision: 4 });
  const oldModel = state.handle!.agent.model;
  let release!: () => void;
  const gate = new Promise<void>((r) => { release = r; });
  const ctx = catalogCtx({
    listModels: async (p: string) => {
      await gate;
      return p === 'deepseek-official' ? [{ provider: p, id: 'deepseek-chat', name: 'Chat' }] : [];
    },
  });
  const result = runModelDirectSwitch(ctx, state, loggerStub(), 'deepseek-chat', undefined);
  rebindToNewSession(state);
  release();
  const outcome = await result;
  await tick();

  assert.equal(outcome.status, 'applied', '静默放弃（结算不带 text，外层 token 守卫本也会丢弃）');
  assert.equal(oldModel.current()?.provider, 'a-demo', '旧 ref 零写入');
  assert.ok(!pushed.some((e) => e.kind === 'command_result'), '无任何反馈卡');
});

test('M3：/effort 能力查询 deferred 期间 rebind → 不向新会话推浮层', async () => {
  const { state, pushed } = makeState({ ref: { current: { provider: 'deepseek-official', model: 'deepseek-reasoner' }, assembled: undefined }, revision: 2 });
  let release!: () => void;
  const gate = new Promise<void>((r) => { release = r; });
  const ctx = catalogCtx({
    resolveModelInfo: async () => {
      await gate;
      return { reasoning: { efforts: [{ id: 'low' }, { id: 'high' }] } };
    },
  });
  const result = runEffortCommand(ctx, state, loggerStub(), undefined);
  rebindToNewSession(state);
  release();
  const outcome = await result;
  await tick();

  assert.equal(outcome.status, 'applied');
  assert.ok(!pushed.some((e) => e.kind === 'model_picker'), '不向新会话推 effort 子阶段');
  assert.ok(!pushed.some((e) => e.kind === 'command_result'), '无任何反馈卡');
});


test('M4：saveSelection reject → 非阻塞失败卡（含原因），会话内应用不回滚', async () => {
  setUiLocale('zh');
  const { state, pushed } = makeState({ ref: { current: { provider: 'deepseek-official', model: 'deepseek-chat' }, assembled: undefined }, revision: 9 });
  const ctx = llmCtx({
    llm: catalogCtx().get('llm'),
    agentDefaultModel: {
      saveSelection: async () => {
        throw new Error('profile store locked');
      },
    },
  });
  handleAction(ctx, {} as never, state, loggerStub(), {
    type: 'model-apply', scope: 'profile',
    provider: 'deepseek-official',
    model: 'deepseek-reasoner',
    reasoningEffort: 'high',
    ...await modelRequest(ctx, state),
  });
  await tick();

  assert.equal(activeModelSelectionOf(state)?.model, 'deepseek-reasoner', '保存失败不回滚会话应用');
  assert.equal(activeModelSelectionOf(state)?.reasoningEffort, 'high');
  const failure = pushed.find(
    (e) => e.kind === 'command_result' && (e.payload as { text: string }).text.includes('未能保存默认设置'),
  );
  assert.ok(failure, '失败有非阻塞错误卡');
  assert.match((failure.payload as { text: string }).text, /写入权限/);
  assert.doesNotMatch(JSON.stringify(failure), /profile store locked/);
  assert.equal(failure ? (failure.payload as { outcome: string }).outcome : undefined, 'warning');
});

test('M4：saveSelection 同步抛错同 reject 分流', async () => {
  setUiLocale('zh');
  const { state, pushed } = makeState({ ref: { current: { provider: 'deepseek-official', model: 'deepseek-chat' }, assembled: undefined }, revision: 9 });
  const ctx = llmCtx({
    llm: catalogCtx().get('llm'),
    agentDefaultModel: {
      saveSelection: () => {
        throw new Error('editor missing');
      },
    },
  });
  handleAction(ctx, {} as never, state, loggerStub(), {
    type: 'model-apply', scope: 'profile',
    provider: 'deepseek-official',
    model: 'deepseek-reasoner',
    reasoningEffort: 'low',
    ...await modelRequest(ctx, state),
  });
  await tick();

  assert.equal(activeModelSelectionOf(state)?.model, 'deepseek-reasoner');
  assert.ok(
    pushed.some(
      (e) => e.kind === 'command_result' && (e.payload as { text: string }).text.includes('未能保存默认设置'),
    ),
    '同步抛错也推失败卡',
  );
});

// X 目录完整性 + capability fail-closed

test('XF-B F3 Scenario A：当前 provider 目录读抛错 + 恰一个其它 provider 命中 → catalog_incomplete 拒绝（路由不翻转）', async () => {
  // 健康扫描下 bbb（当前）会以 ① 胜出；bbb 目录读失败后唯一可见命中是 aaa
  // ——旧实现凭不完整证据把路由翻成 aaa，新合同拒绝（可重试）。
  const saved: unknown[] = [];
  const { state } = makeState({ ref: { current: { provider: 'bbb', model: 'x' }, assembled: undefined }, revision: 4 });
  const ctx = llmCtx({
    llm: {
      listProviders: () => [{ id: 'aaa' }, { id: 'bbb' }],
      listModels: async (p: string) => {
        if (p === 'bbb') throw new Error('current catalog boom');
        return [{ provider: p, id: 'shared-id', name: 'Shared' }];
      },
      resolveCallConfig: async (c: { provider: string; model: string }) => c,
    },
    agentDefaultModel: { saveSelection: (s: unknown) => saved.push(s) },
  });
  const result = await runModelDirectSwitch(ctx, state, loggerStub(), 'shared-id', undefined);

  assert.equal(result.status, 'rejected', '当前 provider 目录读失败时不凭对方命中翻转归属');
  assert.equal(result.status === 'rejected' ? result.outcome : undefined, 'error');
  assert.equal(
    result.status === 'rejected' ? result.text : '',
    t('model.catalog_incomplete', { name: 'shared-id' }),
  );
  assert.equal(activeModelSelectionOf(state)?.provider, 'bbb', '路由不翻转（ref 不动）');
  assert.equal(activeModelSelectionOf(state)?.model, 'x');
  assert.equal(saved.length, 0, '不保存');
});

test('XF-B F3：部分目录失败时可选当前提供方命中项，禁止回退到未列出的模型', async () => {
  // (a) 前段抛错、当前 provider 枚举且命中同 id → ① 仍应用（状态①不需要
  // 枚举完整性）——抛错跳过的遍历鲁棒性合同保活。
  const saved: unknown[] = [];
  const a = makeState({ ref: { current: { provider: 'bbb', model: 'other' }, assembled: undefined }, revision: 4 });
  const ctxA = llmCtx({
    llm: {
      listProviders: () => [{ id: 'throws' }, { id: 'bbb' }],
      listModels: async (p: string) => {
        if (p === 'throws') throw new Error('catalog boom');
        return [{ provider: p, id: 'shared-id', name: 'Shared' }];
      },
      resolveModelInfo: async () => ({}),
      resolveCallConfig: async (c: { provider: string; model: string }) => c,
    },
    agentDefaultModel: { saveSelection: (s: unknown) => saved.push(s) },
  });
  const resultA = await runModelDirectSwitch(ctxA, a.state, loggerStub(), 'shared-id', undefined);
  await tick();
  assert.equal(resultA.status, 'applied', '前段抛错跳过，① 当前 provider 命中仍路由');
  assert.equal(activeModelSelectionOf(a.state)?.provider, 'bbb', '落当前 provider（不回退）');
  assert.equal(activeModelSelectionOf(a.state)?.model, 'shared-id');
  assert.equal(saved.length, 0, '直切只修改当前会话');

  // (b) 不完整扫描全无可见命中，不能假设当前提供方支持该路由。
  const b = makeState({ ref: { current: { provider: 'bbb', model: 'x' }, assembled: undefined }, revision: 4 });
  const ctxB = llmCtx({
    llm: {
      listProviders: () => [{ id: 'throws' }, { id: 'bbb' }],
      listModels: async (p: string) => {
        if (p === 'throws') throw new Error('catalog boom');
        return [{ provider: p, id: 'unrelated', name: 'U' }];
      },
      resolveCallConfig: async (c: { provider: string; model: string }) => c,
    },
  });
  const resultB = await runModelDirectSwitch(ctxB, b.state, loggerStub(), 'not-listed', undefined);
  await tick();
  assert.equal(resultB.status, 'rejected');
  assert.equal(resultB.text, t('model.catalog_incomplete', { name: 'not-listed' }));
  assert.equal(activeModelSelectionOf(b.state)?.model, 'x');
});

test('XF-B F7：/model <name> <effort>——resolveModelInfo 缺失或抛错 → capability_unavailable 拒绝，ref 与 save 不动', async () => {
  const saved: unknown[] = [];
  const llmBase = {
    listProviders: () => [{ id: 'deepseek-official', name: 'DeepSeek' }, { id: 'a-demo', name: 'A-Demo' }],
    listModels: async (p: string) =>
      p === 'deepseek-official'
        ? [{ provider: p, id: 'deepseek-reasoner', name: 'Reasoner' }]
        : [{ provider: p, id: 'a-demo-3.0-flash', name: 'A-Demo Flash' }],
    resolveCallConfig: async (c: { provider: string; model: string }) => c,
  };

  // 缺失（llm 服务面上没有 resolveModelInfo）。
  const absent = makeState({ ref: { current: { provider: 'a-demo', model: 'a-demo-3.0-flash' }, assembled: undefined }, revision: 4 });
  const absentResult = await runModelDirectSwitch(
    llmCtx({ llm: { ...llmBase }, agentDefaultModel: { saveSelection: (s: unknown) => saved.push(s) } }),
    absent.state, loggerStub(), 'deepseek-reasoner', 'high',
  );
  assert.equal(absentResult.status, 'rejected', '能力面缺失 fail-closed（路由已解析也不应用）');
  assert.equal(absentResult.status === 'rejected' ? absentResult.outcome : undefined, 'error');
  assert.equal(absentResult.status === 'rejected' ? absentResult.text : '', t('model.capability_unavailable'));
  assert.equal(activeModelSelectionOf(absent.state)?.provider, 'a-demo', 'ref 不动');
  assert.equal(activeModelSelectionOf(absent.state)?.model, 'a-demo-3.0-flash');
  assert.equal(activeModelSelectionOf(absent.state)?.reasoningEffort, undefined, 'effort 不写');

  // 抛错（同一 fail-closed 分支）。
  const throwing = makeState({ ref: { current: { provider: 'a-demo', model: 'a-demo-3.0-flash' }, assembled: undefined }, revision: 4 });
  const throwingResult = await runModelDirectSwitch(
    llmCtx({
      llm: { ...llmBase, resolveModelInfo: async () => { throw new Error('capability boom'); } },
      agentDefaultModel: { saveSelection: (s: unknown) => saved.push(s) },
    }),
    throwing.state, loggerStub(), 'deepseek-reasoner', 'high',
  );
  assert.equal(throwingResult.status, 'rejected', '能力面抛错同 fail-closed');
  assert.equal(throwingResult.status === 'rejected' ? throwingResult.text : '', t('model.capability_unavailable'));
  assert.equal(activeModelSelectionOf(throwing.state)?.model, 'a-demo-3.0-flash');
  assert.equal(saved.length, 0, '两臂均未走到保存');
});

test('XF-B F7：model-pick-model——revision 相符但 resolveModelInfo 缺失/抛错 → capability 错误卡，不链入不应用', async () => {
  const saved: unknown[] = [];
  const ref = () => ({ current: { provider: 'a-demo', model: 'a-demo-3.0-flash' }, assembled: undefined });

  // 缺失。
  const absent = makeState({ ref: ref(), revision: 6 });
  handleAction(
    llmCtx({
      llm: { resolveCallConfig: async (c: { provider: string; model: string }) => c },
      agentDefaultModel: { saveSelection: (s: unknown) => saved.push(s) },
    }),
    {} as never, absent.state, loggerStub(),
    { type: 'model-pick-model', provider: 'p', model: 'reasoner', ...await modelRequest(readyCatalog(), absent.state) },
  );
  await tick();
  const absentCard = absent.pushed.find((e) => e.kind === 'model_picker' && (e.payload as { stage: string }).stage === 'failed');
  assert.ok(absentCard, 'capability 错误卡');
  assert.equal((absentCard!.payload as { text: string }).text, t('model.capability_unavailable'));
  assert.equal((absentCard!.payload as { outcome: string }).outcome, 'error');
  assert.equal(activeModelSelectionOf(absent.state)?.model, 'a-demo-3.0-flash', '不应用');
  assert.equal(activeModelSelectionOf(absent.state)?.reasoningEffort, undefined);

  // 抛错。
  const throwing = makeState({ ref: ref(), revision: 6 });
  handleAction(
    llmCtx({
      llm: {
        resolveModelInfo: async () => {
          throw new Error('capability boom');
        },
        resolveCallConfig: async (c: { provider: string; model: string }) => c,
      },
      agentDefaultModel: { saveSelection: (s: unknown) => saved.push(s) },
    }),
    {} as never, throwing.state, loggerStub(),
    { type: 'model-pick-model', provider: 'p', model: 'reasoner', ...await modelRequest(readyCatalog(), throwing.state) },
  );
  await tick();
  const throwCard = throwing.pushed.find((e) => e.kind === 'model_picker' && (e.payload as { stage: string }).stage === 'failed');
  assert.ok(throwCard, 'capability 错误卡（抛错臂）');
  assert.equal((throwCard!.payload as { text: string }).text, t('model.capability_unavailable'));
  assert.equal(activeModelSelectionOf(throwing.state)?.model, 'a-demo-3.0-flash');
  assert.equal(saved.length, 0, '两臂均未应用未保存');
});

test('XF-B F7 sibling：/effort——resolveModelInfo 缺失或抛错 → capability_unavailable 拒绝，当前选择不动', async () => {
  const ref = () => ({ current: { provider: 'deepseek-official', model: 'deepseek-reasoner', reasoningEffort: 'low' }, assembled: undefined });

  const absent = makeState({ ref: ref(), revision: 2 });
  const absentResult = await runEffortCommand(llmCtx({ llm: {} }), absent.state, loggerStub(), undefined);
  assert.equal(absentResult.status, 'rejected');
  assert.equal(absentResult.status === 'rejected' ? absentResult.outcome : undefined, 'error');
  assert.equal(absentResult.status === 'rejected' ? absentResult.text : '', t('model.capability_unavailable'));
  assert.equal(activeModelSelectionOf(absent.state)?.reasoningEffort, 'low', 'ref 不动');

  const throwing = makeState({ ref: ref(), revision: 2 });
  const throwingResult = await runEffortCommand(
    llmCtx({ llm: { resolveModelInfo: async () => { throw new Error('capability boom'); } } }),
    throwing.state, loggerStub(), 'high',
  );
  assert.equal(throwingResult.status, 'rejected');
  assert.equal(throwingResult.status === 'rejected' ? throwingResult.text : '', t('model.capability_unavailable'));
  assert.equal(activeModelSelectionOf(throwing.state)?.reasoningEffort, 'low');
});

// freshness: same-window /effort results must not overwrite newer intent

function reasonerState(): { state: RuntimeState; pushed: PresentationEvent[] } {
  return makeState({
    ref: { current: { provider: 'deepseek-official', model: 'deepseek-reasoner', reasoningEffort: 'low' }, assembled: undefined },
    revision: 4,
  });
}

const waitFor = async (predicate: () => boolean): Promise<void> => {
  for (let i = 0; i < 30 && !predicate(); i += 1) await Promise.resolve();
  assert.equal(predicate(), true, 'deferred probe started');
};

test('P1: /effort argument deferred metadata cannot overwrite a newer /model selection or save its route', async () => {
  const { state, pushed } = reasonerState();
  const saved: Array<{ provider: string; model: string; reasoningEffort?: string }> = [];
  let release!: () => void;
  let started = false;
  const gate = new Promise<void>((resolve) => { release = resolve; });
  const ctx = catalogCtx({
    resolveModelInfo: async (_p: string, model: string) => {
      if (model === 'deepseek-reasoner' && !started) {
        started = true;
        await gate;
      }
      return model === 'deepseek-reasoner'
        ? { reasoning: { efforts: [{ id: 'low' }, { id: 'medium' }, { id: 'high' }], defaultEffort: 'medium' } }
        : { reasoning: { efforts: [] } };
    },
    agentDefaultModel: { saveSelection: (selection: { provider: string; model: string; reasoningEffort?: string }) => saved.push(selection) },
  });

  const stale = runEffortCommand(ctx, state, loggerStub(), 'high');
  await waitFor(() => started);
  const newer = await runModelDirectSwitch(ctx, state, loggerStub(), 'deepseek-chat', undefined);
  await tick();
  assert.equal(newer.status, 'applied');
  assert.equal(activeModelSelectionOf(state)?.model, 'deepseek-chat', 'newer direct switch committed');
  const savedBeforeLate = saved.length;

  release();
  const staleOutcome = await stale;
  await tick();

  assert.equal(staleOutcome.status, 'applied', 'stale effort is silently dropped');
  assert.deepEqual(activeModelSelectionOf(state), { provider: 'deepseek-official', model: 'deepseek-chat' }, 'newest route survives');
  assert.deepEqual(saved.slice(savedBeforeLate), [], 'stale effort saved no future default');
  assert.equal(
    pushed.some((event) => event.kind === 'command_result' && /失败|failed|invalid/.test((event.payload as { text?: string }).text ?? '')),
    false,
    'no stale error card was painted',
  );
});

test('P1: /effort argument invalid metadata cannot paint a stale error after a newer /model selection', async () => {
  const { state, pushed } = reasonerState();
  let release!: () => void;
  let started = false;
  const gate = new Promise<void>((resolve) => { release = resolve; });
  const ctx = catalogCtx({
    resolveModelInfo: async (_p: string, model: string) => {
      if (model === 'deepseek-reasoner' && !started) {
        started = true;
        await gate;
      }
      return { reasoning: { efforts: [{ id: 'low' }, { id: 'high' }] } };
    },
  });
  const stale = runEffortCommand(ctx, state, loggerStub(), 'not-an-effort');
  await waitFor(() => started);
  await runModelDirectSwitch(ctx, state, loggerStub(), 'deepseek-chat', undefined);
  await tick();
  const before = pushed.length;
  release();
  const staleOutcome = await stale;
  await tick();

  assert.equal(staleOutcome.status, 'applied');
  assert.deepEqual(activeModelSelectionOf(state), { provider: 'deepseek-official', model: 'deepseek-chat' });
  assert.equal(
    pushed.slice(before).some((event) => event.kind === 'command_result'),
    false,
    'stale effort error is not shown',
  );
});

test('P1: /effort no-arg metadata await cannot open a stale effort picker after a newer /model selection', async () => {
  const { state, pushed } = reasonerState();
  let release!: () => void;
  let awaitStarted = false;
  const gate = new Promise<void>((resolve) => { release = resolve; });
  const ctx = catalogCtx({
    resolveModelInfo: async (_p: string, model: string) => {
      if (model !== 'deepseek-reasoner') return { reasoning: { efforts: [] } };
      awaitStarted = true;
      await gate;
      return { reasoning: { efforts: [{ id: 'low' }, { id: 'high' }] } };
    },
  });
  const stale = runEffortCommand(ctx, state, loggerStub(), undefined);
  await waitFor(() => awaitStarted);
  await runModelDirectSwitch(ctx, state, loggerStub(), 'deepseek-chat', undefined);
  await tick();
  const before = pushed.length;
  release();
  const staleOutcome = await stale;
  await tick();

  assert.equal(staleOutcome.status, 'applied');
  assert.deepEqual(activeModelSelectionOf(state), { provider: 'deepseek-official', model: 'deepseek-chat' });
  assert.equal(
    pushed.slice(before).some((event) => event.kind === 'model_picker' || event.kind === 'command_result'),
    false,
    'late metadata result opens no stale picker or error',
  );
});

test('P1: same-route newer /effort wins over an older deferred effort result', async () => {
  const { state, pushed } = reasonerState();
  const saved: Array<{ provider: string; model: string; reasoningEffort?: string }> = [];
  let release!: () => void;
  let firstStarted = false;
  let calls = 0;
  const gate = new Promise<void>((resolve) => { release = resolve; });
  const ctx = catalogCtx({
    resolveModelInfo: async (_p: string, model: string) => {
      if (model !== 'deepseek-reasoner') return { reasoning: { efforts: [] } };
      calls += 1;
      if (calls === 1) {
        firstStarted = true;
        await gate;
      }
      return { reasoning: { efforts: [{ id: 'low' }, { id: 'medium' }, { id: 'high' }], defaultEffort: 'medium' } };
    },
    agentDefaultModel: { saveSelection: (selection: { provider: string; model: string; reasoningEffort?: string }) => saved.push(selection) },
  });
  const stale = runEffortCommand(ctx, state, loggerStub(), 'high');
  await waitFor(() => firstStarted);
  const newer = await runEffortCommand(ctx, state, loggerStub(), 'low');
  await tick();
  assert.equal(newer.status, 'applied');
  assert.equal(activeModelSelectionOf(state)?.reasoningEffort, 'low', 'newer effort committed first');

  release();
  const staleOutcome = await stale;
  await tick();
  assert.equal(staleOutcome.status, 'applied');
  assert.equal(activeModelSelectionOf(state)?.reasoningEffort, 'low', 'late older effort did not overwrite newer effort');
  const staleSaves = saved.filter((selection) => selection.reasoningEffort === 'high');
  assert.deepEqual(staleSaves, [], 'late older effort saved no future default');
});

test('P1: selection away and back to the same route still rejects the older deferred effort', async () => {
  const { state } = reasonerState();
  let release!: () => void;
  let started = false;
  const gate = new Promise<void>((resolve) => { release = resolve; });
  const ctx = catalogCtx({
    resolveModelInfo: async (_p: string, model: string) => {
      if (model === 'deepseek-reasoner' && !started) {
        started = true;
        await gate;
      }
      return { reasoning: { efforts: [{ id: 'low' }, { id: 'high' }] } };
    },
  });
  const stale = runEffortCommand(ctx, state, loggerStub(), 'high');
  await waitFor(() => started);
  await runModelDirectSwitch(ctx, state, loggerStub(), 'deepseek-chat', undefined);
  await tick();
  await runModelDirectSwitch(ctx, state, loggerStub(), 'deepseek-reasoner', undefined);
  await tick();
  release();
  const staleOutcome = await stale;
  await tick();

  assert.equal(staleOutcome.status, 'applied');
  assert.deepEqual(activeModelSelectionOf(state), { provider: 'deepseek-official', model: 'deepseek-reasoner' }, 'same-route but newer selection survives; older high effort dropped');
});


function saveRejectHarness(): { state: RuntimeState; pushed: PresentationEvent[] } {
  return makeState({
    ref: { current: { provider: 'deepseek-official', model: 'deepseek-reasoner', reasoningEffort: 'low' }, assembled: undefined },
    revision: 4,
  });
}

/** Shared save-feedback fixture: valid direct-switch catalog + injectable save. */
function modelSaveCtx(
  saveSelection: () => Promise<void>,
  resolveModelInfo?: (provider: string, model: string) => Promise<unknown>,
): Context {
  return llmCtx({
    llm: {
      listProviders: () => [{ id: 'deepseek-official' }],
      listModels: async (provider: string) => [
        { provider, id: 'deepseek-reasoner' },
        { provider, id: 'deepseek-chat' },
      ],
      resolveCallConfig: async (route: { provider: string; model: string }) => route,
      resolveModelInfo: resolveModelInfo ?? catalogCtx().get('llm')!.resolveModelInfo,
    },
    agentDefaultModel: { saveSelection },
  });
}

function deferredSave(): { promise: Promise<void>; reject: (error: unknown) => void } {
  let reject!: (error: unknown) => void;
  const promise = new Promise<void>((_resolve, rejectInner) => { reject = rejectInner; });
  return { promise, reject };
}

test('same-intent saveSelection rejection keeps the visible non-blocking failure card', async () => {
  const { state, pushed } = saveRejectHarness();
  const warnings: string[] = [];
  const logger = {
    info: () => {}, warn: (message: unknown) => warnings.push(String(message)),
    error: () => {}, debug: () => {},
  } as unknown as Logger;
  const firstSave = deferredSave();
  let saveCalls = 0;
  const ctx = modelSaveCtx(() => {
    saveCalls += 1;
    return saveCalls === 1 ? firstSave.promise : Promise.resolve();
  });

  applyModelSelection(ctx, state, logger, 'deepseek-official', 'deepseek-chat', undefined, state.modelCatalogRevision, 'profile');
  await state.submitLane.whenIdle();
  await tick();
  assert.equal(saveCalls, 1);
  const before = pushed.length;
  firstSave.reject(new Error('profile write failed for current intent'));
  await tick();
  await tick();

  const failures = pushed.slice(before).filter((event) => event.kind === 'command_result'
    && /未能保存默认设置|Could not save Defaults/.test((event.payload as { text?: string }).text ?? ''));
  assert.equal(failures.length, 1, 'same-intent failure is still shown once');
  assert.doesNotMatch(JSON.stringify(failures), /profile write failed for current intent/);
  assert.equal(warnings.some((line) => line.includes('superseded selection')), false);
});

test('late saveSelection rejection from an older intent is logged, never painted onto the newer model', async () => {
  const { state, pushed } = saveRejectHarness();
  const warnings: string[] = [];
  const logger = {
    info: () => {}, warn: (message: unknown) => warnings.push(String(message)),
    error: () => {}, debug: () => {},
  } as unknown as Logger;
  const firstSave = deferredSave();
  let saveCalls = 0;
  const ctx = modelSaveCtx(() => {
    saveCalls += 1;
    return saveCalls === 1 ? firstSave.promise : Promise.resolve();
  });

  applyModelSelection(ctx, state, logger, 'deepseek-official', 'deepseek-chat', undefined, state.modelCatalogRevision, 'profile');
  await state.submitLane.whenIdle();
  await tick();
  assert.equal(saveCalls, 1);
  assert.equal(activeModelSelectionOf(state)?.model, 'deepseek-chat');

  applyModelSelection(ctx, state, logger, 'deepseek-official', 'deepseek-reasoner', undefined, state.modelCatalogRevision, 'profile');
  await state.submitLane.whenIdle();
  await tick();
  assert.equal(activeModelSelectionOf(state)?.model, 'deepseek-reasoner');
  const before = pushed.length;

  firstSave.reject(new Error('profile write failed for old route'));
  await tick();
  await tick();

  assert.deepEqual(
    pushed.slice(before).filter((event) => event.kind === 'command_result'),
    [],
    'stale save failure is not painted after the newer selection',
  );
  assert.equal(activeModelSelectionOf(state)?.model, 'deepseek-reasoner', 'newer model survives');
  assert.ok(
    warnings.some((line) => line.includes('superseded selection') && !line.includes('profile write failed')),
    'old failure remains diagnosable in the log',
  );
});

test('rejecting newer command does not hide the still-current selection save failure', async () => {
  const { state, pushed } = saveRejectHarness();
  const warnings: string[] = [];
  const logger = {
    info: () => {}, warn: (message: unknown) => warnings.push(String(message)),
    error: () => {}, debug: () => {},
  } as unknown as Logger;
  const firstSave = deferredSave();
  const ctx = modelSaveCtx(() => firstSave.promise);

  applyModelSelection(ctx, state, logger, 'deepseek-official', 'deepseek-chat', undefined, state.modelCatalogRevision, 'profile');
  await state.submitLane.whenIdle();
  await tick();
  assert.equal(activeModelSelectionOf(state)?.model, 'deepseek-chat');

  // A newer effort command rejects before mutating the current selection.
  const rejected = await runEffortCommand(ctx, state, logger, 'turbo');
  assert.equal(rejected.status, 'rejected');
  assert.equal(activeModelSelectionOf(state)?.model, 'deepseek-chat', 'rejected intent left the selection unchanged');

  const before = pushed.length;
  firstSave.reject(new Error('profile write failed for still-current route'));
  await tick();
  await tick();

  const failures = pushed.slice(before).filter((event) => event.kind === 'command_result'
    && /未能保存默认设置|Could not save Defaults/.test((event.payload as { text?: string }).text ?? ''));
  assert.equal(failures.length, 1, 'current selection save failure remains visible after a rejected newer intent');
  assert.doesNotMatch(JSON.stringify(failures), /profile write failed for still-current route/);
  assert.equal(warnings.some((line) => line.includes('superseded selection')), false);
});

test('pending newer command does not hide the still-current selection save failure', async () => {
  const { state, pushed } = saveRejectHarness();
  const warnings: string[] = [];
  const logger = {
    info: () => {}, warn: (message: unknown) => warnings.push(String(message)),
    error: () => {}, debug: () => {},
  } as unknown as Logger;
  const firstSave = deferredSave();
  let releaseMetadata!: () => void;
  let metadataStarted = false;
  const metadataGate = new Promise<unknown>((resolve) => { releaseMetadata = () => resolve(null); });
  const ctx = modelSaveCtx(() => firstSave.promise, async (_provider, model) => {
    if (model !== 'deepseek-reasoner') return {};
    metadataStarted = true;
    return metadataGate;
  });

  applyModelSelection(ctx, state, logger, 'deepseek-official', 'deepseek-chat', undefined, state.modelCatalogRevision, 'profile');
  await state.submitLane.whenIdle();
  await tick();
  const newer = runModelDirectSwitch(ctx, state, logger, 'deepseek-reasoner', 'high');
  await waitFor(() => metadataStarted);

  const before = pushed.length;
  firstSave.reject(new Error('profile write failed while a newer request is pending'));
  await tick();
  await tick();
  const failures = pushed.slice(before).filter((event) => event.kind === 'command_result'
    && /未能保存默认设置|Could not save Defaults/.test((event.payload as { text?: string }).text ?? ''));
  assert.equal(failures.length, 1, 'pending newer request does not make the effective selection stale');
  assert.equal(activeModelSelectionOf(state)?.model, 'deepseek-chat');

  releaseMetadata();
  const outcome = await newer;
  await tick();
  assert.equal(outcome.status, 'rejected', 'newer pending command rejects without mutating');
  assert.equal(activeModelSelectionOf(state)?.model, 'deepseek-chat');
});

test('same-route re-application owns its save result; the older instance failure is diagnostic only', async () => {
  const { state, pushed } = saveRejectHarness();
  const warnings: string[] = [];
  const logger = {
    info: () => {}, warn: (message: unknown) => warnings.push(String(message)),
    error: () => {}, debug: () => {},
  } as unknown as Logger;
  const firstSave = deferredSave();
  let saveCalls = 0;
  const ctx = modelSaveCtx(() => {
    saveCalls += 1;
    return saveCalls === 1 ? firstSave.promise : Promise.resolve();
  });

  applyModelSelection(ctx, state, logger, 'deepseek-official', 'deepseek-chat', undefined, state.modelCatalogRevision, 'profile');
  await state.submitLane.whenIdle();
  await tick();
  assert.equal(saveCalls, 1);
  applyModelSelection(ctx, state, logger, 'deepseek-official', 'deepseek-chat', undefined, state.modelCatalogRevision, 'profile');
  await state.submitLane.whenIdle();
  await tick();
  assert.equal(saveCalls, 2);
  const before = pushed.length;

  firstSave.reject(new Error('profile write failed for the previous selection instance'));
  await tick();
  await tick();

  assert.deepEqual(
    pushed.slice(before).filter((event) => event.kind === 'command_result'),
    [],
    'old same-route instance failure is not attributed to the newer instance',
  );
  assert.equal(activeModelSelectionOf(state)?.model, 'deepseek-chat');
  assert.ok(
    warnings.some((line) => line.includes('superseded selection') && !line.includes('profile write failed')),
    'old same-route failure remains diagnosable',
  );
});

test('save failure from a backgrounded entry never paints the other session (fixture switch)', async () => {
  const { state, pushed } = saveRejectHarness();
  const warnings: string[] = [];
  const logger = {
    info: () => {}, warn: (message: unknown) => warnings.push(String(message)),
    error: () => {}, debug: () => {},
  } as unknown as Logger;
  const firstSave = deferredSave();
  const ctx = modelSaveCtx(() => firstSave.promise);

  applyModelSelection(ctx, state, logger, 'deepseek-official', 'deepseek-chat', undefined, state.modelCatalogRevision, 'profile');
  await state.submitLane.whenIdle();
  await tick();

  const otherSession = { id: 'session-b', header: { id: 'session-b', cwd: '/tmp' }, seq: 0, snapshotEvents: () => [] };
  bindTestWindow(state, {
    session: otherSession,
    handle: { agent: { id: 'agent-b', session: otherSession, cancel() {}, whenIdle: async () => {} } },
    modelSelection: { current: { provider: 'other-provider', model: 'other-model' }, assembled: undefined },
  });
  const before = pushed.length;
  firstSave.reject(new Error('profile write failed for background selection'));
  await tick();
  await tick();

  assert.deepEqual(
    pushed.slice(before).filter((event) => event.kind === 'command_result'),
    [],
    'background failure is not painted into the new window',
  );
  assert.ok(
    warnings.some((line) => line.includes('background session') && !line.includes('profile write failed')),
    'background failure remains diagnosable',
  );
});

test('omitted effort follows the matching session or saved route, and explicit Auto clears it', async () => {
  const { state } = reasonerState();
  const saved = { provider: 'deepseek-official', model: 'deepseek-reasoner', reasoningEffort: 'high' };
  const ctx = {
    get(key: string) {
      return key === 'agentDefaultModel' ? { currentSelection: () => saved } : catalogCtx().get(key);
    },
  } as Context;
  const switchTo = async (model: string, effort?: string) => {
    assert.equal((await runModelDirectSwitch(ctx, state, loggerStub(), model, effort)).status, 'applied');
    await tick();
    return activeModelSelectionOf(state)?.reasoningEffort;
  };
  assert.equal(await switchTo('deepseek-reasoner', 'low'), 'low');
  assert.equal(await switchTo('deepseek-reasoner'), 'low');
  assert.equal(await switchTo('deepseek-chat'), undefined);
  assert.equal(await switchTo('deepseek-reasoner'), 'high');
  assert.equal(await switchTo('deepseek-reasoner', 'Auto'), undefined);
  assert.equal((await runEffortCommand(ctx, state, loggerStub(), 'low')).status, 'applied');
  await tick();
  assert.equal(activeModelSelectionOf(state)?.reasoningEffort, 'low');
  assert.equal((await runEffortCommand(ctx, state, loggerStub(), 'Auto')).status, 'applied');
  await tick();
  assert.equal(activeModelSelectionOf(state)?.reasoningEffort, undefined);
});
