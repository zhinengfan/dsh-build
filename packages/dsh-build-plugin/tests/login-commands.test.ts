/**
 * 命令面（1/2/4/5b/5c 的 TS 切片）：
 *
 * - `/login` `/logout` 注册进官方 registry 形状：`recordInput: false`
 *  （宿主 command/run·done 载荷因此省略原始参数）、`/login` 带
 *   `[provider]` 输入提示、`takesOverInput` 经 per-agent 视图 overlay 生效；
 * - `/login` `/logout` 无参推一帧 `login_attempt` listing 控制事件
 *   （RESYNC_CONTROL_SEQ 哨兵 + control + revision）；
 * `/login <未知>`：恰好一行 error、零状态变化、绝不回显参数（4/5c：
 *   第二个词构造为密钥形态，断言它不出现在日志、command_result、草稿与
 *   任何事件里）；
 * - 我们自己的全部日志分支（执行 / 丢弃 / 冻结期回装）对这两条命令只打印
 *   命令名，其它命令的原文回装不变（回归面）。
 *
 * 登录尝试本体（begin/prompt/flow/写入/登出删除）是下一片 —— `loginBegin`
 * 未接线时 `/login <已知>` 只给一行中性 command_result。
 */
import { test } from 'node:test';
import assert from 'node:assert/strict';
import type { Context, Logger } from '@deepseek-ai/cordis';

import { handleAction } from '../src/index.js';
import type { RuntimeState } from '../src/index.js';
import { handleActionStage4 } from '../src/actions.js';
import { CommandBridge } from '../src/commands.js';
import type { CommandBridgeOptions, CommandRuntimeLike } from '../src/commands.js';
import { setUiLocale, t } from '../src/i18n.js';
import { buildLoginListingEvent, buildLoginRows, buildLoginUnavailableEvent, loginRowId } from '../src/login.js';
import type { LoginSurfaceContext } from '../src/login.js';
import { SubmitLane } from '../src/runtime/submit-lane.js';
import { SubmissionQueueProjection } from '../src/runtime/submission-queue.js';
import { AgentTransitionCoordinator } from '../src/runtime/agent-transition.js';
import { RESYNC_CONTROL_SEQ } from '../src/types.js';
import type { NativeBinding, PluginConfig, PresentationEvent, TuiAction } from '../src/types.js';
import { adoptLegacyWindow, bindTestWindow, windowOf } from './helpers/window.js';

// 本套件断言 zh 基线文案 —— 显式钉住 locale。
setUiLocale('zh');

/** 记录型 logger：日志泄漏断言靠它，吞掉的 logger 断言不了。 */
function recordingLogger(): Logger & { lines: string[] } {
  const lines: string[] = [];
  const push = (message: string) => lines.push(message);
  return { lines, info: push, warn: push, error: push, debug: push } as never;
}

/** 登录行模型所需的宿主活面假体（与 src/login.ts 的 duck 型对接）。 */
interface FakeSurface {
  entries?: Array<{ key: string; label: string; methods: Array<{ id: string; label: string }> }>;
  /** CredentialKey 联接形 → record configured。 */
  records?: Record<string, boolean>;
  /** 引用名 → configured。 */
  refs?: Record<string, boolean>;
  /** settings `llm-pi-ai` 的 value 段（providers 字典）。 */
  providers?: Record<string, { apiKeyEnv?: string }>;
  /** settings schema（credential-ref 回退路径的假体）。 */
  schema?: unknown;
}

function surfaceContext(surface: FakeSurface): LoginSurfaceContext {
  return {
    authorization:
      surface.entries === undefined
        ? undefined
        : { list: () => surface.entries!.map((entry) => ({ ...entry, inFlight: false })) },
    credentials: {
      describeRecord: async (key) => ({ configured: surface.records?.[key] === true }),
      describe: async (ref) => ({ configured: surface.refs?.[ref] === true, source: 'file', writable: true }),
    },
    settings: {
      describe: () => [
        {
          ns: 'llm-pi-ai',
          value: { providers: surface.providers ?? {} },
          ...(surface.schema === undefined ? {} : { schema: surface.schema }),
        },
      ],
    },
  };
}

const DEFAULT_SURFACE: FakeSurface = {
  entries: [
    { key: 'llm-pi-ai/zhipu', label: 'zhipu', methods: [{ id: 'oauth', label: '浏览器登录' }] },
    { key: 'deepseek-account-platform/default', label: 'DeepSeek', methods: [{ id: 'browser', label: 'browser' }] },
  ],
  providers: {},
};

interface HarnessHooks {
  /** 挂起 loginListingEvent（测 generation 过期的丢弃分支）。 */
  gate?: Promise<void>;
  /** `/login <provider>` 直达回调 spy（返回值固定 'started'）。 */
  loginBegin?: (rowId: string) => 'started' | 'unsupported';
}

interface Harness {
  ctx: Context;
  config: PluginConfig;
  state: RuntimeState;
  logger: Logger & { lines: string[] };
  pushed: PresentationEvent[];
  registry: Map<string, { name: string; input?: { hint: string }; recordInput?: boolean; handler: () => unknown }>;
  beginCalls: string[];
}

function makeHarness(surface: FakeSurface = DEFAULT_SURFACE, hooks: HarnessHooks = {}): Harness {
  const agent = {
    id: 'agent-1',
    status: 'idle',
    session: {
      id: 'session-1',
      header: { cwd: '/w', id: 'session-1' },
      seq: 1,
      snapshotEvents: () => [{ type: 'permission/preset' }],
      append: () => {},
    },
    followup: () => {},
    cancel: () => {},
    whenIdle: async () => {},
    dispose: async () => {},
  };
  const pushed: PresentationEvent[] = [];
  const native: NativeBinding = {
    startTui: () => {},
    pushEvents: (batch) => pushed.push(...batch),
    dispose: () => {},
  };
  const registry = new Map<string, { name: string; input?: { hint: string }; recordInput?: boolean; handler: () => unknown }>();
  const runtime: CommandRuntimeLike = {
    list: () => [...registry.values()] as never,
    register: (def) => {
      registry.set(def.name, def as never);
      return () => registry.delete(def.name);
    },
    async execute(_agent, line) {
      const def = registry.get(line.trim().split(' ')[0]!.slice(1));
      if (def === undefined) return undefined;
      const result = await def.handler();
      return { commandId: 'cmd', result } as never;
    },
  };
  const ctx = {
    get: (name: string): unknown => (name === 'commands' ? runtime : undefined),
    on: () => () => false,
  } as unknown as Context;
  const beginCalls: string[] = [];
  // revision 与生产 lifecycle 同款：读 bridge 的推送指针 +1 —— 解析构建不占号。
  const bridgeRef: { current: CommandBridge | null } = { current: null };
  const options: CommandBridgeOptions = {
    displayPickerEvent: () => ({ seq: RESYNC_CONTROL_SEQ, kind: 'display_picker', payload: {}, control: true }),
    statusPickerEvent: () => ({ seq: RESYNC_CONTROL_SEQ, kind: 'status_picker', payload: {}, control: true }),
    screenModeEvent: () => ({ seq: RESYNC_CONTROL_SEQ, kind: 'screen_mode', payload: {}, control: true }),
    expandEvent: () => ({ seq: RESYNC_CONTROL_SEQ, kind: 'expand', payload: {}, control: true }),
    rewindPickerEvent: () => ({ seq: RESYNC_CONTROL_SEQ, kind: 'rewind_picker', payload: {}, control: true }),
    modelPickerEvent: () => ({ seq: RESYNC_CONTROL_SEQ, kind: 'model_picker', payload: {}, control: true }),
    permissionPickerEvent: () => ({ seq: RESYNC_CONTROL_SEQ, kind: 'permission_picker', payload: {}, control: true }),
    ...(hooks.loginBegin === undefined
      ? {}
      : {
          loginBegin: (rowId: string) => {
            beginCalls.push(rowId);
            return hooks.loginBegin!(rowId);
          },
        }),
    loginListingEvent: async () => {
      if (hooks.gate !== undefined) await hooks.gate;
      const rows = await buildLoginRows(surfaceContext(surface));
      if (rows === null) return buildLoginUnavailableEvent();
      return buildLoginListingEvent(rows, (bridgeRef.current?.loginRevision ?? 0) + 1, '');
    },
  };
  const bridge = new CommandBridge((event) => pushed.push(event), () => {}, options);
  bridgeRef.current = bridge;
  const state = {
    disposed: false,
    inputStopped: false,
    resyncRequested: false,
    sessions: null,
    session: agent.session,
    handle: { agent },
    native,
    batcher: null,
    disposeListener: null,
    disposeVisibilityWatch: null,
    toolPresenter: null,
    approvalAnswerer: null,
    disposeApproval: null,
    questionBridge: null,
    disposeQuestions: null,
    commandBridge: bridge,
    disposeCommands: null,
    disposeQueueWatch: null,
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
    lastSeq: 0,
    snapshotBuilder: null,
    disposeSnapshotTimer: null,
    workSurfaces: null,
    submitLane: new SubmitLane(),
    queueProjection: new SubmissionQueueProjection(),
    fileReferenceQuery: null,
    transitionCoordinator: new AgentTransitionCoordinator(),
  } as unknown as RuntimeState;
  adoptLegacyWindow(state);
  bridge.install({ commands: runtime, on: () => () => false }, agent as never);
  return {
    ctx,
    config: { batchDelayMs: 1 } as unknown as PluginConfig,
    state,
    logger: recordingLogger(),
    pushed,
    registry,
    beginCalls,
  };
}

const flush = (): Promise<void> => new Promise((resolve) => setTimeout(resolve, 0));

function submit(h: Harness, line: string): void {
  handleAction(h.ctx, h.config, h.state, h.logger, { type: 'command-submit', line } as TuiAction);
}


test('注册形状：/login /logout 存在、recordInput:false、takesOverInput 经 overlay 生效', () => {
  const h = makeHarness();
  const login = h.registry.get('login');
  const logout = h.registry.get('logout');
  assert.ok(login !== undefined && logout !== undefined, '两条命令都注册进官方 registry');
  assert.equal(login!.recordInput, false, '/login recordInput 关闭（宿主省略 command/run·done 的 args）');
  assert.equal(logout!.recordInput, false, '/logout recordInput 关闭');
  assert.deepEqual(login!.input, { hint: '[provider]' }, '/login 带参数提示');
  assert.equal(logout!.input, undefined, '/logout 无参数提示');
  // takesOverInput 是 per-agent 视图 overlay（refresh 推送的 commands 事件载荷
  // 是唯一生效面；宿主 normalizeDefinition 剥掉 register 上的未知字段）。
  const commandsEvent = h.pushed.find((e) => e.kind === 'commands');
  assert.ok(commandsEvent !== undefined, 'install 触发 registry 视图推送');
  const commands = (commandsEvent!.payload as {
    commands: Array<{ name: string; takesOverInput?: boolean; submitBare?: boolean }>;
  }).commands;
  const dto = Object.fromEntries(commands.map((c) => [c.name, c]));
  assert.equal(dto['login']?.takesOverInput, true, '开模态语义声明接管输入');
  assert.equal(dto['logout']?.takesOverInput, true);
  assert.equal(dto['exit']?.takesOverInput, undefined, '不标注的命令保持缺席');
  // 的交互：输入 `/login` 直接 Enter 就打开列表 —— 菜单的裸 token
  // Enter 走 submitBare（Rust 只在视图 DTO 上认这个字段）。
  assert.equal(dto['login']?.submitBare, true, '裸 /login Enter 即时提交（不再链式等参数）');
  assert.equal(dto['logout']?.submitBare, undefined, '/logout 既有键位行为不变');
});


test('/login 无参：推一帧 listing 控制事件（RESYNC 哨兵 + control + revision）', async () => {
  const h = makeHarness();
  submit(h, '/login');
  await flush();
  const listings = h.pushed.filter((e) => e.kind === 'login_attempt');
  assert.equal(listings.length, 1, '恰好一帧全量快照');
  assert.equal(listings[0]!.control, true);
  assert.equal(listings[0]!.seq, RESYNC_CONTROL_SEQ, '控制事件用哨兵 seq');
  const payload = listings[0]!.payload as {
    revision: number;
    phase: string;
    list: { rows: Array<{ id: string; kind: string }>; filter: string };
  };
  assert.equal(payload.phase, 'listing');
  assert.equal(payload.revision, 1);
  assert.equal(payload.list.filter, '');
  assert.ok(payload.list.rows.length >= 2, '默认面有 zhipu flow + DeepSeek 账号行');
  assert.ok(payload.list.rows.some((r) => r.kind === 'flow'));
  assert.ok(payload.list.rows.some((r) => r.kind === 'account'));
  assert.equal((h.state.commandBridge as CommandBridge).loginRevision, 1, '推送推进 revision 判据');
});

test('/logout 无参：推同一 listing（登出目标集合是下一片的事）', async () => {
  const h = makeHarness();
  submit(h, '/logout');
  await flush();
  assert.equal(h.pushed.filter((e) => e.kind === 'login_attempt').length, 1);
  assert.equal((h.state.commandBridge as CommandBridge).loginRevision, 1);
});


test('/login <未知>：恰好一行 error、零状态变化、参数（密钥形态）不出现', async () => {
  const secret = 'sk-fixture-1';
  const h = makeHarness();
  submit(h, `/login ${secret}`);
  await flush();
  assert.equal(h.pushed.filter((e) => e.kind === 'login_attempt').length, 0, '零状态变化：不开列表');
  const results = h.pushed.filter((e) => e.kind === 'command_result');
  assert.equal(results.length, 1, '只一行反馈');
  const payload = results[0]!.payload as { text: string; outcome?: string };
  assert.equal(payload.outcome, 'error');
  assert.equal(payload.text, t('login.unknown'), '未知目标文案（不含用户输入插值）');
  assert.equal(
    h.pushed.filter((e) => e.kind !== 'commands').length,
    1,
    '除这一行外零事件（无 draft_restore 等；commands 视图事件来自 install，不算状态变化）',
  );
  const logText = h.logger.lines.join('\n');
  assert.ok(!logText.includes(secret), '日志不出现参数');
  assert.ok(logText.includes('command executed: /login'), '执行日志只出现命令名');
});

test('/login <未知> 后无参 /login：解析构建不占 revision 号，判据保持一致', async () => {
  const h = makeHarness();
  submit(h, '/login no-such-provider');
  await flush();
  submit(h, '/login');
  await flush();
  const listings = h.pushed.filter((e) => e.kind === 'login_attempt');
  assert.equal(listings.length, 1);
  assert.equal((listings[0]!.payload as { revision: number }).revision, 1, '解析构建不消耗帧号');
  assert.equal((h.state.commandBridge as CommandBridge).loginRevision, 1);
});


test('执行分支：/logout <词> 只打印命令名，反馈中性不回显', async () => {
  const word = 'DEEPSEEK_API_KEY_VALUE_456';
  const h = makeHarness();
  submit(h, `/logout ${word}`);
  await flush();
  assert.equal(h.pushed.filter((e) => e.kind === 'login_attempt').length, 0);
  const results = h.pushed.filter((e) => e.kind === 'command_result');
  assert.equal(results.length, 1);
  const payload = results[0]!.payload as { text: string; outcome?: string };
  assert.equal(payload.outcome, undefined, '中性（无 ✓/✗ 前缀）');
  assert.ok(!payload.text.includes(word), 'command_result 不回显参数');
  const logText = h.logger.lines.join('\n');
  assert.ok(!logText.includes(word), '日志不出现参数');
  assert.ok(logText.includes('command executed: /logout'), '日志只出现命令名');
});

test('冻结期回装（:440）：/login 的参数不进草稿，只回装命令名', async () => {
  const secret = 'DEEPSEEK_API_KEY_VALUE_789';
  const h = makeHarness();
  h.state.inputStopped = true;
  submit(h, `/login ${secret}`);
  await flush();
  const restores = h.pushed.filter((e) => e.kind === 'draft_restore');
  assert.equal(restores.length, 1, '可见恢复握手仍发生');
  assert.equal(
    (restores[0]!.payload as { text: string }).text,
    '/login',
    '只回装命令名：参数绝不进屏幕草稿（可被再次提交/进 history）',
  );
  assert.ok(!JSON.stringify(h.pushed).includes(secret), '任何事件都不出现参数');
  assert.ok(!h.logger.lines.join('\n').includes(secret), '日志不出现参数');
});

test('冻结期对照（回归面）：非 login 命令的原文回装保持不变', async () => {
  const h = makeHarness();
  h.state.inputStopped = true;
  submit(h, '/echo hello-world');
  await flush();
  const restores = h.pushed.filter((e) => e.kind === 'draft_restore');
  assert.equal(restores.length, 1);
  assert.equal((restores[0]!.payload as { text: string }).text, '/echo hello-world', '其它命令原文回装');
});

test('丢弃分支：generation 过期时日志只记命令名', async () => {
  const secret = 'sk-fixture-2';
  let release!: () => void;
  const gate = new Promise<void>((resolve) => {
    release = resolve;
  });
  const h = makeHarness(DEFAULT_SURFACE, { gate });
  submit(h, `/login ${secret}`);
  // execute 正挂在 loginListingEvent 的 gate 上 —— 此刻旋转会话身份使
  // deliveryAllowed 失效（token 属于旋转前的 session id）。
  bindTestWindow(h.state, { session: { ...h.state.session!, id: 'session-rotated' } as typeof h.state.session });
  release();
  await flush();
  const logText = h.logger.lines.join('\n');
  assert.ok(logText.includes('command-submit dropped'), '走到丢弃分支');
  assert.ok(!logText.includes(secret), '丢弃日志不出现参数');
  assert.ok(!JSON.stringify(h.pushed).includes(secret), '零结算（丢弃后不推任何事件）');
});


test('/login <已知> 且 loginBegin 未接线：一行中性 command_result，不开尝试不开列表', async () => {
  const h = makeHarness();
  submit(h, '/login zhipu');
  await flush();
  assert.equal(h.pushed.filter((e) => e.kind === 'login_attempt').length, 0, '不开列表');
  const results = h.pushed.filter((e) => e.kind === 'command_result');
  assert.equal(results.length, 1);
  const payload = results[0]!.payload as { text: string; outcome?: string };
  assert.equal(payload.text, t('login.unsupported'));
  assert.equal(payload.outcome, undefined, '中性');
});


test('/login <provider> 单方式：仍直达该行（快捷入口保留）', async () => {
  const h = makeHarness(DEFAULT_SURFACE, { loginBegin: () => 'started' });
  submit(h, '/login zhipu');
  await flush();
  assert.deepEqual(
    h.beginCalls,
    [loginRowId({ provider: 'zhipu', source: 'llm-pi-ai', refOrKey: 'zhipu', method: 'oauth' })],
    '单一方式直达 begin',
  );
  assert.equal(h.pushed.filter((e) => e.kind === 'login_attempt').length, 0, '不额外开列表');
});

test('/login <provider> 多方式：先开列表让用户选，不猜第一个方法', async () => {
  const h = makeHarness(
    {
      entries: [
        {
          key: 'llm-pi-ai/acme',
          label: 'Acme',
          methods: [
            { id: 'oauth', label: '浏览器登录' },
            { id: 'api-key', label: 'API Key' },
          ],
        },
      ],
      providers: { acme: {} },
    },
    { loginBegin: () => 'started' },
  );
  submit(h, '/login acme');
  await flush();
  assert.deepEqual(h.beginCalls, [], '多方式绝不静默选第一个');
  const listings = h.pushed.filter((e) => e.kind === 'login_attempt');
  assert.equal(listings.length, 1, '开列表让用户选方式');
  const payload = listings[0]!.payload as {
    revision: number;
    list: {
      rows: Array<{ id: string; detail?: string; kind: string }>;
      filter: string;
      focusIds?: string[];
    };
  };
  assert.equal(payload.list.rows.length, 2, '每个方式一行（完整行表不变）');
  assert.deepEqual(
    payload.list.rows.map((row) => row.detail),
    ['浏览器登录', 'API Key'],
    '方式名清楚可辨',
  );
  // 初始可见集是宿主精确命中的行 id（`focusIds`），搜索框带上同一个词作为
  // 可见上下文；行表与行身份原样保留，清空/编辑搜索即可恢复完整列表。
  const acmeIds = [
    loginRowId({ provider: 'acme', source: 'llm-pi-ai', refOrKey: 'acme', method: 'oauth' }),
    loginRowId({ provider: 'acme', source: 'llm-pi-ai', refOrKey: 'acme', method: 'api-key' }),
  ];
  assert.equal(payload.list.filter, 'acme', '搜索框带上 provider 词（可见上下文）');
  assert.deepEqual(payload.list.focusIds, acmeIds, '初始可见集 = 精确命中的方式行');
  assert.deepEqual(
    payload.list.rows.map((row) => row.id),
    acmeIds,
    '行身份不变（Enter 按原 id 回传）',
  );
  assert.equal(payload.revision, 1, '只加命中集/过滤词，不占新 revision');
  const results = h.pushed.filter((e) => e.kind === 'command_result');
  assert.equal(results.length, 0, '打开选择列表本身就是反馈');
});

test('/login openai 与 openai-codex 并存：初始可见集只含精确命中的 provider', async () => {
  // 审查反例：按名命中是「解码 provider/label 精确匹配」，搜索是子串匹配——
  // 只塞 filter 时 `openai` 会混入 `openai-codex`；命中集必须严格只含
  // openai 的方式行，同时完整行表保留（清空搜索可浏览全部）。
  const h = makeHarness(
    {
      entries: [
        {
          key: 'llm-pi-ai/openai',
          label: 'OpenAI',
          methods: [
            { id: 'oauth', label: '浏览器登录' },
            { id: 'api-key', label: 'API Key' },
          ],
        },
        {
          key: 'llm-pi-ai/openai-codex',
          label: 'OpenAI Codex',
          methods: [
            { id: 'oauth', label: '浏览器登录' },
            { id: 'api-key', label: 'API Key' },
          ],
        },
      ],
      providers: { openai: {}, 'openai-codex': {} },
    },
    { loginBegin: () => 'started' },
  );
  submit(h, '/login openai');
  await flush();
  assert.deepEqual(h.beginCalls, [], '多方式不静默选第一个');
  const listing = h.pushed.find((e) => e.kind === 'login_attempt')!;
  const payload = listing.payload as unknown as {
    list: { rows: Array<{ id: string; label: string }>; filter: string; focusIds?: string[] };
  };
  const openaiIds = [
    loginRowId({ provider: 'openai', source: 'llm-pi-ai', refOrKey: 'openai', method: 'oauth' }),
    loginRowId({ provider: 'openai', source: 'llm-pi-ai', refOrKey: 'openai', method: 'api-key' }),
  ];
  assert.equal(payload.list.rows.length, 4, '行表完整（两个 provider 各两种方式）');
  assert.deepEqual(payload.list.focusIds, openaiIds, '初始可见集只含 openai 的两行，不混入 openai-codex');
  assert.equal(
    payload.list.focusIds!.some((id) => id.includes('openai-codex')),
    false,
    '同名前缀 provider 不在命中集里',
  );
  assert.equal(payload.list.filter, 'openai', '搜索框词仍是用户输入');
});

test('/login <provider> 命中行的 id 含编码字符：命中集仍包含它（不靠 id 子串）', async () => {
  // 审查反例：provider id 的编码字符会让「搜索词在 id 里」失效——命中集按
  // 行 id 精确给出，初始可见性不依赖子串。
  const h = makeHarness(
    {
      entries: [
        {
          key: 'llm-pi-ai/a+b',
          label: 'Provider',
          methods: [
            { id: 'oauth', label: '浏览器登录' },
            { id: 'api-key', label: 'API Key' },
          ],
        },
      ],
      providers: { 'a+b': {} },
    },
    { loginBegin: () => 'started' },
  );
  submit(h, '/login a+b');
  await flush();
  const listing = h.pushed.find((e) => e.kind === 'login_attempt')!;
  const payload = listing.payload as unknown as {
    list: { rows: Array<{ id: string; label: string; detail?: string }>; filter: string; focusIds?: string[] };
  };
  const first = payload.list.rows[0]!;
  assert.equal(first.id.includes('a+b'), false, '编码后的 id 不含明文的搜索词');
  assert.equal(first.label.toLowerCase().includes('a+b'), false, 'label 也不含搜索词');
  assert.deepEqual(
    payload.list.focusIds,
    payload.list.rows.map((row) => row.id),
    '命中集按精确行 id 给出，编码字符不影响可见性',
  );
});

test('/login deepseek 多个账号方式：同一选择规则开过滤列表，不取第一种', async () => {
  // 账号基座当前只注册一种方式；此处用 stub 面钉住「宿主将来扩方式」时
  // 不被无依据地取第一种。
  const h = makeHarness(
    {
      entries: [
        {
          key: 'deepseek-account-platform/default',
          label: 'DeepSeek',
          methods: [
            { id: 'browser', label: '浏览器登录' },
            { id: 'device', label: '设备码登录' },
          ],
        },
      ],
    },
    { loginBegin: () => 'started' },
  );
  submit(h, '/login deepseek');
  await flush();
  assert.deepEqual(h.beginCalls, [], '多个账号方式不静默取第一种');
  const listings = h.pushed.filter((e) => e.kind === 'login_attempt');
  assert.equal(listings.length, 1, '开列表让用户选账号方式');
  const payload = listings[0]!.payload as {
    list: { rows: Array<{ id: string; kind: string; detail?: string }>; filter: string; focusIds?: string[] };
  };
  assert.equal(payload.list.filter, 'deepseek', '搜索框词指到 deepseek');
  assert.deepEqual(
    payload.list.focusIds,
    payload.list.rows.map((row) => row.id),
    '初始可见集 = 两个账号方式行',
  );
  assert.deepEqual(
    payload.list.rows.map((row) => `${row.kind}:${row.detail}`),
    ['account:浏览器登录', 'account:设备码登录'],
    '两个账号方式各自成行',
  );
});


test('未知命令分支：制表符分隔的 /login 参数绝不进 command_result（L1 反例回归）', async () => {
  // 宿主命令文法把 `\t`/`\n`/`\r` 与空格并列为分隔符（`parseCommand` 的
  // `/^\/([a-z][a-z0-9_-]*)(?=$|[\t\n\r ])/`）。命令未注册（降级/未接线）时
  // 走 unknown 臂：只按空格切名字会把整行（含误粘的密钥）当成命令名推进
  // command_result —— 一条会渲染到屏幕的事件。此测试钉死脱敏名。
  const secret = 'sk-fixture-0';
  const h = makeHarness();
  bindTestWindow(h.state, {
    commandBridge: {
      execute: async () => ({ kind: 'unknown' }),
      loginRevision: 0,
    },
  });
  handleActionStage4(
    h.ctx,
    h.config,
    h.state,
    h.logger,
    { type: 'command-submit', line: `/login\t${secret}` } as never,
    h.state.handle!.agent,
  );
  await flush();
  const resultText = h.pushed
    .filter((e) => e.kind === 'command_result')
    .map((e) => JSON.stringify(e.payload))
    .join('\n');
  assert.ok(resultText.length > 0, 'unknown 臂推了一行 command_result');
  assert.ok(!resultText.includes(secret), `command_result 不得出现参数：${resultText}`);
  assert.ok(!resultText.includes(secret.slice(-6)), '后缀片段同样不得出现');
  assert.equal(resultText.includes('/login'), true, '只留命令名');
  assert.ok(!h.logger.lines.join('\n').includes(secret), '日志不得出现参数');
});

// 5b: each command must reach each branch, rather than inferring
// coverage for logout from login's use of a shared helper.
for (const command of ['login', 'logout'] as const) {
  for (const branch of ['unknown', 'dropped', 'executed', 'frozen-draft'] as const) {
    test(`W20 5b /${command} × ${branch}: logs, results and drafts omit every argument suffix`, async () => {
      const secret = `sk_W20_${command}_${branch}_9X4Q7Z2V`;
      let release!: () => void;
      const gate = new Promise<void>((resolve) => { release = resolve; });
      const h = makeHarness(DEFAULT_SURFACE, branch === 'dropped' ? { gate } : {});
      assert.equal(h.registry.get(command)!.recordInput, false, 'real registration definition opts out of args recording');

      if (branch === 'unknown') {
        bindTestWindow(h.state, {
          commandBridge: {
            execute: async () => ({ kind: 'unknown' }),
            loginRevision: 0,
          },
        });
        handleActionStage4(h.ctx, h.config, h.state, h.logger,
          { type: 'command-submit', line: `/${command}\t${secret}` } as never, h.state.handle!.agent);
      } else {
        if (branch === 'frozen-draft') h.state.inputStopped = true;
        submit(h, `/${command} ${secret}`);
        if (branch === 'dropped') {
          bindTestWindow(h.state, { session: { ...h.state.session!, id: 'session-rotated' } as typeof h.state.session });
          release();
        }
      }
      await flush();

      const log = h.logger.lines.join('\n');
      const results = h.pushed.filter((event) => event.kind === 'command_result');
      if (branch === 'unknown') {
        assert.ok(log.includes(`unknown command: /${command}`), 'unknown branch really ran');
        assert.equal(results.length, 1);
        assert.ok((results[0]!.payload as { text: string }).text.includes(`/${command}`));
      } else if (branch === 'dropped') {
        assert.ok(log.includes('command-submit dropped'), 'generation guard really dropped delivery');
        assert.equal(results.length, 0);
      } else if (branch === 'executed') {
        assert.ok(log.includes(`command executed: /${command}`), 'execution branch really ran');
        assert.equal(results.length, 1);
      } else {
        const drafts = h.pushed.filter((event) => event.kind === 'draft_restore');
        assert.equal(drafts.length, 1, 'freeze restores a visible draft');
        assert.equal((drafts[0]!.payload as { text: string }).text, `/${command}`);
        assert.equal(results.length, 1, 'freeze also reports the switch in progress');
      }
      const surface = JSON.stringify({ logs: h.logger.lines, events: h.pushed });
      for (let start = 0; start + 4 <= secret.length; start++) {
        assert.ok(!surface.includes(secret.slice(start)), 'no plaintext or suffix of length >= 4 in our exits');
      }
    });
  }
}
