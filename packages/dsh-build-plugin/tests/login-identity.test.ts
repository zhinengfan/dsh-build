/**
 * 统一行身份（13e 的 TS 切片）：
 *
 * - 身份编码单射、可逆、跨帧稳定（`{provider, source, refOrKey, method?}`）；
 * - 「同一 provider 同时有 record 与有效引用」：行 identity 完整可区分，
 *   带 apiKeyEnv 的 profile 不跑 flow —— 入口是 reference 行；
 * - 「DeepSeek 三行」（账号 / key 引用 / pi-ai flow）身份互异且完整；
 *   双轴三场景（profile 缺 / 不带 apiKeyEnv / 带 apiKeyEnv）逐格断言；
 * - 行状态语义：账号行据公开账号视图（已登录/未登录），key 行只陈述
 *   已配置/未配置/已配置未启用；读失败或 seam 缺席 → 显式「状态未知」；
 * - 按名命令多目标时先列出让用户选，不猜、不全做（bridge 级断言）；
 * - 空列表中性 emptyHint；ctx.authorization 缺失 → 中性降级不崩。
 */
import { test } from 'node:test';
import assert from 'node:assert/strict';
import type { Context, Logger } from '@deepseek-ai/cordis';

import { handleAction } from '../src/index.js';
import type { RuntimeState } from '../src/index.js';
import { CommandBridge } from '../src/commands.js';
import { LoginBridge } from '../src/login-bridge.js';
import type { LoginBeginRequest } from '../src/login-bridge.js';
import type { CommandBridgeOptions, CommandRuntimeLike } from '../src/commands.js';
import { setUiLocale, t } from '../src/i18n.js';
import {
  buildLoginListingEvent,
  buildLoginRows,
  buildLoginUnavailableEvent,
  decodeLoginRowId,
  loginRowId,
  orderLoginRows,
} from '../src/login.js';
import type { LoginRow, LoginSurfaceContext } from '../src/login.js';
import { SubmitLane } from '../src/runtime/submit-lane.js';
import { SubmissionQueueProjection } from '../src/runtime/submission-queue.js';
import { AgentTransitionCoordinator } from '../src/runtime/agent-transition.js';
import { RESYNC_CONTROL_SEQ } from '../src/types.js';
import type { NativeBinding, PluginConfig, PresentationEvent, TuiAction } from '../src/types.js';
import { adoptLegacyWindow, bindTestWindow, windowOf } from './helpers/window.js';

setUiLocale('zh');

function loggerStub(): Logger {
  return { info: () => {}, warn: () => {}, error: () => {}, debug: () => {} } as unknown as Logger;
}

/** 与 login-commands.test.ts 同款的宿主活面假体。 */
interface FakeSurface {
  entries?: Array<{ key: string; label: string; methods: Array<{ id: string; label: string }> }>;
  records?: Record<string, boolean>;
  refs?: Record<string, boolean>;
  providers?: Record<string, { apiKeyEnv?: string }>;
  schema?: unknown;
  /** 账号臂公开状态面：值 = getState 返回的 status；'throws' = 读失败；缺席 = 服务不在。 */
  account?: 'credential-stored' | 'signed-out' | 'throws';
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
    ...(surface.account === undefined
      ? {}
      : {
          account: {
            getState: async () => {
              if (surface.account === 'throws') throw new Error('probe: account getState failed');
              return { status: surface.account! };
            },
          },
        }),
  };
}

const DEEPSEEK_BOTH_ENTRIES = [
  { key: 'llm-pi-ai/deepseek', label: 'deepseek', methods: [{ id: 'oauth', label: 'OAuth' }] },
  { key: 'deepseek-account-platform/default', label: 'DeepSeek', methods: [{ id: 'browser', label: 'browser' }] },
];


test('行身份编码：纯函数、单射、可逆', () => {
  const base = { provider: 'deepseek', source: 'llm-pi-ai', refOrKey: 'deepseek' };
  assert.equal(loginRowId(base), loginRowId({ ...base }), '同一次会话内推导是纯函数 → 跨帧稳定');
  const encoded = loginRowId(base);
  assert.deepEqual(decodeLoginRowId(encoded), { provider: 'deepseek', source: 'llm-pi-ai', refOrKey: 'deepseek' });
  assert.notEqual(
    loginRowId(base),
    loginRowId({ ...base, method: 'oauth' }),
    'method 参与身份（同 provider 的两个方法各自成行）',
  );
  // 单射：段内 ':' 被编码，联接不产生歧义碰撞。
  const a = loginRowId({ provider: 'p', source: 's', refOrKey: 'x:y', method: 'z' });
  const b = loginRowId({ provider: 'p', source: 's', refOrKey: 'x', method: 'y:z' });
  assert.notEqual(a, b, 'encodeURIComponent 保证段内分隔符不泄漏');
  assert.deepEqual(decodeLoginRowId(a), { provider: 'p', source: 's', refOrKey: 'x:y', method: 'z' });
  assert.equal(decodeLoginRowId('not-an-identity'), null, '畸形 id 可识别（调用方跳过）');
});


test('record 与有效引用并存：行 identity 完整、入口是 reference 行（record 无人读）', async () => {
  const rows = (await buildLoginRows(
    surfaceContext({
      entries: [{ key: 'llm-pi-ai/openrouter', label: 'openrouter', methods: [{ id: 'oauth', label: 'OAuth' }] }],
      records: { 'llm-pi-ai/openrouter': true },
      refs: { OPENROUTER_API_KEY: true },
      providers: { openrouter: { apiKeyEnv: 'OPENROUTER_API_KEY' } },
    }),
  ))!;
  assert.equal(rows.length, 1, 'profile 带 apiKeyEnv → flow 行不跑 flow，唯一入口是 reference 行');
  const row = rows[0]!;
  assert.equal(row.kind, 'reference');
  assert.deepEqual(decodeLoginRowId(loginRowId(row.identity)), row.identity, '行 identity 完整可逆');
  assert.deepEqual(
    { ...row.identity },
    { provider: 'openrouter', source: 'llm-pi-ai', refOrKey: 'openrouter' },
    'identity 四元组齐全（reference 行无 method）',
  );
  assert.equal(row.status, 'configured', '引用 configured → 已配置（不称已登录）');
  assert.equal(row.detail, 'OPENROUTER_API_KEY', '次行标注引用名（非值）');
  // identity 可区分：同一 provider 的假想 flow 行身份 ≠ reference 行身份。
  assert.notEqual(
    loginRowId(row.identity),
    loginRowId({ provider: 'openrouter', source: 'llm-pi-ai', refOrKey: 'openrouter', method: 'oauth' }),
  );
});


test('DeepSeek 三行身份（账号 / key 引用 / pi-ai flow）互异且完整', () => {
  const identities = [
    { provider: 'deepseek', source: 'deepseek-account-platform', refOrKey: 'default', method: 'browser' },
    { provider: 'deepseek', source: 'llm-pi-ai', refOrKey: 'deepseek', method: 'oauth' },
    { provider: 'deepseek', source: 'llm-pi-ai', refOrKey: 'deepseek' },
  ];
  const ids = identities.map(loginRowId);
  assert.equal(new Set(ids).size, 3, '三行身份互异（删除目标由 identity 决定，不存在「默认删 record」）');
  for (const [index, id] of ids.entries()) {
    const decoded = decodeLoginRowId(id);
    assert.ok(decoded !== null, `身份 ${index} 可解码`);
    assert.deepEqual(decoded, identities[index]);
  }
});

test('DeepSeek 双轴三场景：profile 缺 → 只账号行；不带 apiKeyEnv → +flow；带 → +reference', async () => {
  // ① profile 不存在 → flow 行过滤（原生账号行顶替）。
  const withoutProfile = (await buildLoginRows(surfaceContext({ entries: DEEPSEEK_BOTH_ENTRIES, providers: {} })))!;
  assert.deepEqual(
    withoutProfile.map((r) => r.kind),
    ['account'],
    'llm-pi-ai/deepseek flow 行在无 deepseek profile 时不出现（验收 2）',
  );
  // ② profile 存在不带 apiKeyEnv → flow 行保留且可登。
  const plainProfile = (await buildLoginRows(
    surfaceContext({ entries: DEEPSEEK_BOTH_ENTRIES, providers: { deepseek: {} } }),
  ))!;
  assert.deepEqual(
    plainProfile.map((r) => r.kind),
    ['flow', 'account'],
  );
  const flowRow = plainProfile[0]!;
  assert.equal(flowRow.identity.provider, 'deepseek');
  assert.equal(flowRow.identity.method, 'oauth');
  assert.equal(flowRow.status, 'not-configured', '无 record → 未配置');
  // ③ profile 带 apiKeyEnv → 不跑 flow（走引用）：flow 行过滤、reference 行顶替。
  const refProfile = (await buildLoginRows(
    surfaceContext({
      entries: DEEPSEEK_BOTH_ENTRIES,
      providers: { deepseek: { apiKeyEnv: 'DEEPSEEK_API_KEY' } },
      refs: { DEEPSEEK_API_KEY: false },
    }),
  ))!;
  assert.deepEqual(
    refProfile.map((r) => r.kind),
    ['account', 'reference'],
    '账号行 + key 引用行（走引用），flow 行不出现',
  );
  const refRow = refProfile[1]!;
  assert.equal(refRow.detail, 'DEEPSEEK_API_KEY');
  assert.equal(refRow.status, 'not-configured', '引用未 configured → 未配置');
});


test('key 行状态：未配置 / 已配置 / 已配置未启用；读失败 → 状态未知（不冒充未配置）', async () => {
  const entries = [
    { key: 'llm-pi-ai/kimi', label: 'kimi', methods: [{ id: 'oauth', label: 'OAuth' }] },
    { key: 'deepseek-account-platform/default', label: 'DeepSeek', methods: [{ id: 'browser', label: 'browser' }] },
  ];
  const kimiRow = async (surface: FakeSurface): Promise<{ status?: string }> => {
    const rows = (await buildLoginRows(surfaceContext(surface)))!;
    return rows.find((r) => r.identity.provider === 'kimi')!;
  };
  // 未配置：无 record。
  assert.equal((await kimiRow({ entries, providers: { kimi: {} } })).status, 'not-configured');
  // 已配置：record 在 + profile 在。
  assert.equal(
    (await kimiRow({ entries, providers: { kimi: {} }, records: { 'llm-pi-ai/kimi': true } })).status,
    'configured',
  );
  // 已配置未启用：record 在而 profile 缺。
  assert.equal(
    (await kimiRow({ entries, providers: {}, records: { 'llm-pi-ai/kimi': true } })).status,
    'configured-not-enabled',
    '「Enter 只补写 profile、不重新登录」的行标注来源',
  );
  // 读失败：describeRecord 抛错 ≠ 没有 record。
  const failed = await buildLoginRows({
    ...surfaceContext({ entries, providers: { kimi: {} } }),
    credentials: {
      describeRecord: async () => {
        throw new Error('probe: credentials unreadable');
      },
      describe: async () => {
        throw new Error('probe: credentials unreadable');
      },
    },
  });
  assert.equal(failed!.find((r) => r.identity.provider === 'kimi')!.status, 'unknown', '读失败 → 状态未知');
  // credentials seam 缺席：同样不可观测。
  assert.equal(
    (await buildLoginRows({ ...surfaceContext({ entries, providers: { kimi: {} } }), credentials: undefined }))!.find(
      (r) => r.identity.provider === 'kimi',
    )!.status,
    'unknown',
  );
});

test('账号行状态：credential-stored → 已登录、signed-out → 未登录、读失败/无 seam → 状态未知', async () => {
  const entries = [
    { key: 'deepseek-account-platform/default', label: 'DeepSeek', methods: [{ id: 'browser', label: 'browser' }] },
  ];
  const accountStatus = async (surface: FakeSurface): Promise<string | undefined> => {
    const rows = (await buildLoginRows(surfaceContext(surface)))!;
    return rows.find((r) => r.kind === 'account')!.status;
  };
  assert.equal(await accountStatus({ entries, account: 'credential-stored' }), 'signed-in');
  assert.equal(await accountStatus({ entries, account: 'signed-out' }), 'signed-out');
  assert.equal(await accountStatus({ entries, account: 'throws' }), 'unknown', 'getState 抛错 → 不称未登录');
  assert.equal(await accountStatus({ entries }), 'unknown', '账号服务缺席 → 状态未知');
  // 账号状态只据公开 getState：不读 credentials record（同 key 的 record 不参与账号行判定）。
  const rows = (await buildLoginRows(surfaceContext({ entries, account: 'signed-out', records: { 'deepseek-account-platform/default': true } })))!;
  assert.equal(rows.find((r) => r.kind === 'account')!.status, 'signed-out', 'record 存在不代表账号已登录');
});

test('reference 行状态：configured → 已配置、false → 未配置、读失败 → 状态未知', async () => {
  const surface: FakeSurface = {
    entries: [{ key: 'llm-pi-ai/openrouter', label: 'openrouter', methods: [{ id: 'oauth', label: 'OAuth' }] }],
    providers: { openrouter: { apiKeyEnv: 'OPENROUTER_API_KEY' } },
    refs: { OPENROUTER_API_KEY: true },
  };
  const refStatus = async (config: { refs?: Record<string, boolean>; throwDescribe?: boolean }): Promise<string | undefined> => {
    const context = surfaceContext({ ...surface, refs: config.refs ?? surface.refs });
    if (config.throwDescribe === true) {
      context.credentials = {
        describeRecord: async () => ({ configured: false }),
        describe: async () => {
          throw new Error('probe: reference unreadable');
        },
      };
    }
    const rows = (await buildLoginRows(context))!;
    return rows.find((r) => r.kind === 'reference')!.status;
  };
  assert.equal(await refStatus({ refs: { OPENROUTER_API_KEY: true } }), 'configured');
  assert.equal(await refStatus({ refs: { OPENROUTER_API_KEY: false } }), 'not-configured');
  assert.equal(await refStatus({ throwDescribe: true }), 'unknown');
});

test('同一 provider 多方式分行：每个 method 一行、各自身份与状态', async () => {
  const rows = (await buildLoginRows(
    surfaceContext({
      entries: [
        {
          key: 'llm-pi-ai/acme',
          label: 'Acme',
          methods: [
            { id: 'oauth', label: '浏览器登录' },
            { id: 'api-key', label: 'API key' },
          ],
        },
      ],
      providers: { acme: {} },
      records: { 'llm-pi-ai/acme': true },
    }),
  ))!;
  assert.equal(rows.length, 2, '两个方式各自成行');
  assert.deepEqual(
    rows.map((row) => row.identity.method),
    ['oauth', 'api-key'],
    '行序 = entry/method 注册序',
  );
  assert.deepEqual(
    rows.map((row) => row.detail),
    ['浏览器登录', 'API key'],
    '次行展示方式名',
  );
  assert.equal(new Set(rows.map((row) => loginRowId(row.identity))).size, 2, '行 id 不同（可分别选择）');
  assert.deepEqual(rows.map((row) => row.status), ['configured', 'configured']);
});


test('orderLoginRows：可用行优先，稳定分组，行身份与组内相对序不变', () => {
  const row = (provider: string, status: LoginRow['status']): LoginRow => ({
    identity: { provider, source: 'llm-pi-ai', refOrKey: provider },
    kind: 'flow',
    label: provider,
    ...(status === undefined ? {} : { status }),
  });
  const rows = [
    row('alpha', 'not-configured'),
    row('beta', 'configured'),
    row('delta', 'configured-not-enabled'),
    row('account', 'signed-out'),
    row('gamma', 'signed-in'),
    row('omega', 'unknown'),
    row('plain', undefined),
  ];
  const ordered = orderLoginRows(rows);
  assert.deepEqual(
    ordered.map((entry) => entry.identity.provider),
    ['beta', 'delta', 'gamma', 'alpha', 'account', 'omega', 'plain'],
    '已登录/已配置/已配置未启用在前（组内原序），其余保持原序',
  );
  assert.deepEqual(
    rows.map((entry) => entry.identity.provider),
    ['alpha', 'beta', 'delta', 'account', 'gamma', 'omega', 'plain'],
    '排序不改动输入数组',
  );
  assert.deepEqual(
    ordered.map((entry) => loginRowId(entry.identity)).sort(),
    rows.map((entry) => loginRowId(entry.identity)).sort(),
    '行身份集合不变（Enter 仍回传原 id）',
  );
});

test('listing payload 采用已登录/已配置优先的行序（排序只在数据源做一次）', async () => {
  const rows = (await buildLoginRows(
    surfaceContext({
      entries: [
        { key: 'llm-pi-ai/alpha', label: 'Alpha', methods: [{ id: 'oauth', label: 'OAuth' }] },
        { key: 'llm-pi-ai/beta', label: 'Beta', methods: [{ id: 'oauth', label: 'OAuth' }] },
        { key: 'llm-pi-ai/delta', label: 'Delta', methods: [{ id: 'api-key', label: 'API key' }] },
        { key: 'deepseek-account-platform/default', label: 'DeepSeek', methods: [{ id: 'browser', label: 'browser' }] },
      ],
      // alpha 未配置；beta 已配置（walk flow）；delta record 在而 profile 缺
      // → 已配置未启用；账号行未登录；gamma 是引用行（已配置）。
      records: { 'llm-pi-ai/beta': true, 'llm-pi-ai/delta': true },
      providers: { beta: {}, gamma: { apiKeyEnv: 'GAMMA_KEY' } },
      refs: { GAMMA_KEY: true },
      account: 'signed-out',
    }),
  ))!;
  assert.deepEqual(
    rows.map((entry) => entry.identity.provider),
    ['alpha', 'beta', 'delta', 'deepseek', 'gamma'],
    '构建序仍是注册序（排序不在 buildLoginRows 里做）',
  );
  const payload = buildLoginListingEvent(rows, 1, '').payload as {
    list: { rows: Array<{ id: string; label: string; status?: string }> };
  };
  assert.deepEqual(
    payload.list.rows.map((entry) => entry.status),
    ['configured', 'configured-not-enabled', 'configured', 'not-configured', 'signed-out'],
    '已配置（含未启用）行在前；未配置/未登录行在后',
  );
  assert.deepEqual(
    payload.list.rows.map((entry) => entry.id),
    orderLoginRows(rows).map((entry) => loginRowId(entry.identity)),
    'payload 行序 = 唯一排序点的结果（Rust 不再重排）',
  );
});


test('空列表：payload 带中性 emptyHint', async () => {
  const rows = (await buildLoginRows(surfaceContext({ entries: [], providers: {} })))!;
  assert.equal(rows.length, 0);
  const payload = buildLoginListingEvent(rows, 1, '').payload as {
    list: { rows: unknown[]; emptyHint?: string; filter: string };
  };
  assert.equal(payload.list.rows.length, 0);
  assert.equal(payload.list.emptyHint, t('login.list.empty'));
  assert.equal(payload.list.filter, '');
});

test('中性降级：ctx.authorization 缺失 → null + 一行 command_result（不崩）', async () => {
  assert.equal(await buildLoginRows(surfaceContext({})), null, 'seam 缺席返回降级信号');
  const event = buildLoginUnavailableEvent();
  assert.equal(event.kind, 'command_result');
  assert.equal(event.control, true);
  assert.equal(event.seq, RESYNC_CONTROL_SEQ);
  assert.equal((event.payload as { text: string }).text, t('login.unavailable'));
});

test('schema credential-ref 回退：value 缺 apiKeyEnv 时读叶子的 meta.default', async () => {
  const rows = (await buildLoginRows(
    surfaceContext({
      entries: [{ key: 'llm-pi-ai/ztop', label: 'ztop', methods: [{ id: 'oauth', label: 'OAuth' }] }],
      providers: { ztop: {} },
      schema: {
        type: 'object',
        children: {
          providers: {
            type: 'object',
            inner: {
              apiKeyEnv: { type: 'string', meta: { role: 'credential-ref', default: 'ZTOP_API_KEY' } },
            },
          },
        },
      },
    }),
  ))!;
  const refRow = rows.find((r) => r.kind === 'reference');
  assert.ok(refRow !== undefined, 'schema 默认引用让 reference 行成立');
  assert.equal(refRow!.detail, 'ZTOP_API_KEY');
  assert.equal(rows.some((r) => r.kind === 'flow'), false, '有引用即不跑 flow');
});

test('pi-ai 的 providers.<id>.apiKeyEnv 无 schema 默认（R2 seam-facts §5 实测）：schema 无 credential-ref 叶时不造引用行', async () => {
  // coordinator 更正：apiKeyEnv 只经
  // `ctx.settings.describe().find(d => d.ns === ns).value.apiKeyEnv` 读取；
  // llm-deepseek 的 DEEPSEEK_API_KEY 默认在**那个 ns** 的 schema 叶子上，
  // pi-ai 的 providers 模板没有默认 —— 无 credential-ref 叶 → 无回退，
  // 不带 apiKeyEnv 的 profile 保留 flow 行，绝不凭空造引用行。
  const rows = (await buildLoginRows(
    surfaceContext({
      entries: [{ key: 'llm-pi-ai/ztop', label: 'ztop', methods: [{ id: 'oauth', label: 'OAuth' }] }],
      providers: { ztop: {} },
      schema: {
        type: 'object',
        children: {
          providers: { type: 'object', inner: { apiKeyEnv: { type: 'string' } } },
        },
      },
    }),
  ))!;
  assert.deepEqual(
    rows.map((r) => r.kind),
    ['flow'],
    '无 credential-ref 叶 → 无回退 → flow 行保留',
  );
});


interface Harness {
  ctx: Context;
  config: PluginConfig;
  state: RuntimeState;
  logger: Logger;
  pushed: PresentationEvent[];
  beginCalls: string[];
}

function makeHarness(surface: FakeSurface, begin?: (rowId: string) => 'started' | 'unsupported'): Harness {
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
  const registry = new Map<string, { name: string; handler: () => unknown }>();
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
  const options: CommandBridgeOptions = {
    displayPickerEvent: () => ({ seq: RESYNC_CONTROL_SEQ, kind: 'display_picker', payload: {}, control: true }),
    statusPickerEvent: () => ({ seq: RESYNC_CONTROL_SEQ, kind: 'status_picker', payload: {}, control: true }),
    screenModeEvent: () => ({ seq: RESYNC_CONTROL_SEQ, kind: 'screen_mode', payload: {}, control: true }),
    expandEvent: () => ({ seq: RESYNC_CONTROL_SEQ, kind: 'expand', payload: {}, control: true }),
    rewindPickerEvent: () => ({ seq: RESYNC_CONTROL_SEQ, kind: 'rewind_picker', payload: {}, control: true }),
    modelPickerEvent: () => ({ seq: RESYNC_CONTROL_SEQ, kind: 'model_picker', payload: {}, control: true }),
    permissionPickerEvent: () => ({ seq: RESYNC_CONTROL_SEQ, kind: 'permission_picker', payload: {}, control: true }),
    loginBegin: (rowId: string) => {
      beginCalls.push(rowId);
      return begin?.(rowId) ?? 'started';
    },
    loginListingEvent: async () => {
      const rows = (await buildLoginRows(surfaceContext(surface)))!;
      return buildLoginListingEvent(rows, 1, '');
    },
  };
  const bridge = new CommandBridge((event) => pushed.push(event), () => {}, options);
  const state = {
    disposed: false,
    inputStopped: false,
    session: agent.session,
    handle: { agent },
    native,
    commandBridge: bridge,
    tuiReady: true,
    submitLane: new SubmitLane(),
    queueProjection: new SubmissionQueueProjection(),
    transitionCoordinator: new AgentTransitionCoordinator(),
    modelSelectionRef: { current: undefined, assembled: undefined },
    workSurfaces: null,
  } as unknown as RuntimeState;
  adoptLegacyWindow(state);
  bridge.install({ commands: runtime, on: () => () => false }, agent as never);
  return {
    ctx,
    config: { batchDelayMs: 1 } as unknown as PluginConfig,
    state,
    logger: loggerStub(),
    pushed,
    beginCalls,
  };
}

const flush = (): Promise<void> => new Promise((resolve) => setTimeout(resolve, 0));

function submit(h: Harness, line: string): void {
  handleAction(h.ctx, h.config, h.state, h.logger, { type: 'command-submit', line } as TuiAction);
}

// 起（coordinator 授权更新，依据 2 的 链 /10-03）：
// `/login deepseek` 一词固定直达账号臂（startSignIn），不走「多目标先列出」——
// 这是按名直达规则的唯一明示例外；13e 的「不猜」语义由本文件其余多目标用例与
// deepseek-account-login.test.ts 的「账号行不在列 → 落回列表」用例承载。
test('多目标 /login deepseek（账号 + key 引用）：固定直达账号臂，不推列表（验收 2 明示例外）', async () => {
  const h = makeHarness({
    entries: DEEPSEEK_BOTH_ENTRIES,
    providers: { deepseek: { apiKeyEnv: 'DEEPSEEK_API_KEY' } },
  });
  submit(h, '/login deepseek');
  await flush();
  assert.equal(h.pushed.filter((e) => e.kind === 'login_attempt').length, 0, '直达不开列表');
  assert.deepEqual(
    h.beginCalls,
    [
      loginRowId({
        provider: 'deepseek',
        source: 'deepseek-account-platform',
        refOrKey: 'default',
        method: 'browser',
      }),
    ],
    '固定直达账号行（key 备选臂不从词进入）',
  );
});

test('单目标 /login zhipu：直达 loginBegin(rowId)，rowId 解码即行身份', async () => {
  const h = makeHarness({
    entries: [
      { key: 'llm-pi-ai/zhipu', label: 'zhipu', methods: [{ id: 'oauth', label: '浏览器登录' }] },
      { key: 'deepseek-account-platform/default', label: 'DeepSeek', methods: [{ id: 'browser', label: 'browser' }] },
    ],
    providers: {},
  });
  submit(h, '/login ZhiPu');
  await flush();
  assert.equal(h.pushed.filter((e) => e.kind === 'login_attempt').length, 0, '直达不开列表');
  assert.equal(h.beginCalls.length, 1, '大小写不敏感命中，恰好一次直达');
  const identity = decodeLoginRowId(h.beginCalls[0]!);
  assert.equal(identity?.provider, 'zhipu');
  assert.equal(identity?.source, 'llm-pi-ai');
  assert.equal(identity?.method, 'oauth', '多方法取第一个交互方法');
});

test('W20 3 github-copilot oauth/api-key: distinct rows/methods share the provider key and settle without crossing records', async () => {
  const key = 'llm-pi-ai/github-copilot';
  const otherKey = 'llm-pi-ai/zhipu';
  const surface: FakeSurface = {
    entries: [
      { key, label: 'github-copilot', methods: [{ id: 'oauth', label: 'OAuth' }, { id: 'api-key', label: 'API key' }] },
      { key: otherKey, label: 'zhipu', methods: [{ id: 'oauth', label: 'OAuth' }] },
    ],
  };
  const rows = (await buildLoginRows(surfaceContext(surface)))!.filter((row) => row.identity.provider === 'github-copilot');
  assert.equal(rows.length, 2);
  assert.notEqual(loginRowId(rows[0]!.identity), loginRowId(rows[1]!.identity));
  assert.deepEqual(rows.map((row) => row.identity.method), ['oauth', 'api-key']);
  // Official seam: two methods of ONE flow share one CredentialKey. Method
  // belongs to row identity / begin request, never to the record key.
  assert.deepEqual(rows.map((row) => `${row.identity.source}/${row.identity.refOrKey}`), [key, key]);
  const records = new Map([[otherKey, 'UNCHANGED_OTHER_PROVIDER']]);
  const writes: Array<{ key: string; method: string }> = [];
  const requests: Array<{ key: string; method?: string }> = [];
  const outcomes: string[] = [];
  for (const row of rows) {
    const method = row.identity.method!;
    let release!: () => void;
    const gate = new Promise<void>((resolve) => { release = resolve; });
    let bridge!: LoginBridge;
    let h!: Harness;
    const authorization = {
      list: () => surface.entries!.map((entry) => ({ ...entry, inFlight: false })),
      cancel: () => assert.fail('no cancellation expected'),
      begin: async (request: LoginBeginRequest) => {
        requests.push({ key: request.key, method: request.method });
        assert.equal(request.key, key);
        assert.equal(request.method, method, 'selected method reaches its own flow arm');
        request.interaction.notify({ message: `copilot ${method}`, code: method });
        await gate;
        writes.push({ key: request.key, method: request.method! });
        records.set(request.key, request.method!);
        return { status: 'authorized' as const };
      },
    };
    h = makeHarness(surface, (rowId) => {
      const commandBridge = h.state.commandBridge as CommandBridge;
      bridge = new LoginBridge({
        authorization,
        resolveRow: (id) => rows.find((candidate) => loginRowId(candidate.identity) === id),
        credentials: { describeRecord: async (recordKey) => ({ configured: records.has(recordKey) }) },
        logger: h.logger,
        onSettled: () => () => {},
        onRecordUpdated: () => () => {},
        pushControl: (event) => { commandBridge.advanceLoginRevision(event); h.pushed.push(event); },
        pushResult: (text, outcome) => h.pushed.push({ seq: RESYNC_CONTROL_SEQ, kind: 'command_result', control: true,
          payload: { text, ...(outcome === undefined ? {} : { outcome }) } }),
      }, commandBridge.loginRevision);
      commandBridge.loginBridge = bridge;
      return bridge.begin(rowId);
    });
    submit(h, '/login');
    await flush();
    const listing = h.pushed.find((event) => event.kind === 'login_attempt')!.payload as {
      revision: number; list: { rows: Array<{ id: string }> };
    };
    const rowId = loginRowId(row.identity);
    assert.ok(listing.list.rows.some((candidate) => candidate.id === rowId), 'both methods are selectable in the actual listing');
    const resultsBefore = h.pushed.filter((event) => event.kind === 'command_result').length;
    handleAction(h.ctx, h.config, h.state, h.logger, { type: 'login-select', revision: listing.revision, rowId });
    await flush();
    const waiting = h.pushed.find((event) => event.kind === 'login_attempt' &&
      (event.payload as { phase: string }).phase === 'waiting_browser')!.payload as { browser: { message: string; code: string } };
    assert.deepEqual(waiting.browser, { message: `copilot ${method}`, code: method }, 'method-specific result did not cross rows');
    assert.equal(bridge.settled, false, 'selected arm remains pending until its own gate');
    assert.equal(h.pushed.filter((event) => event.kind === 'command_result').length, resultsBefore);
    release();
    await flush();
    const closed = h.pushed.filter((event) => event.kind === 'login_attempt' &&
      (event.payload as { phase: string }).phase === 'closed');
    assert.equal(closed.length, 1, 'each selected row settles exactly once');
    outcomes.push((closed[0]!.payload as { settled: { outcome: string } }).settled.outcome);
    assert.equal(h.pushed.filter((event) => event.kind === 'command_result').length, resultsBefore + 1);
    assert.deepEqual(h.beginCalls, [rowId], 'selection invokes only the chosen row');
    assert.equal(records.get(key), method, 'current arm wrote only the shared copilot record');
    assert.equal(records.get(otherKey), 'UNCHANGED_OTHER_PROVIDER');
    bridge.dispose();
  }
  assert.deepEqual(requests, [{ key, method: 'oauth' }, { key, method: 'api-key' }]);
  assert.deepEqual(writes, [{ key, method: 'oauth' }, { key, method: 'api-key' }]);
  assert.deepEqual(outcomes, ['authorized', 'authorized']);
  assert.equal(records.size, 2, 'no synthetic per-method record keys or other-provider writes');
});
