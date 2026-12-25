/**
 * 原生适配器优先（11/13/13f 的 TS 切片）：
 *
 * - 映射表三项启动核对逐项构造失败 → 该行停用（不出现在登录列表行集合）
 *   且诊断点名失败的行/字段（`login.native.check_failed`）；
 * - 引用名读取路径：`describe().value.apiKeyEnv` 生效值优先（用户改过则
 *   跟随用户的值——key 臂写入目标断言），缺失回退 schema `credential-ref`
 *   叶子的 `meta.default`（实测 `DEEPSEEK_API_KEY` 的引用化形状）；
 * - `llm-pi-ai.providers.deepseek` 三态与映射行的并列表现：不存在 → flow
 *   行过滤（原生行顶替）；存在且不带 `apiKeyEnv` → flow 行保留且可登
 *   （seam begin 真发）；带 `apiKeyEnv` → flow 行不出现（不跑 flow），
 *   由 reference 行 + 原生行承载；
 * 差集守卫：`listProviders` 减 pi-ai 目录与本表已登记路由
 *   非空 → 点名该路由名；已知宿主形态（deepseek-official/deepseek-account）
 *   必须为空——账号行从表里消失时此断言红并点名 `deepseek-account`。
 */
import { test } from 'node:test';
import assert from 'node:assert/strict';
import type { Logger } from '@deepseek-ai/cordis';

import { setUiLocale, t } from '../src/i18n.js';
import { buildLoginRows, loginRowId } from '../src/login.js';
import type { LoginRow, LoginSurfaceContext } from '../src/login.js';
import { LoginBridge } from '../src/login-bridge.js';
import type { LoginBeginRequest } from '../src/login-bridge.js';
import {
  buildNativeLoginRows,
  checkNativeEntries,
  NATIVE_PROVIDER_ENTRIES,
  piAiCatalogIdsFromSeam,
  unclaimedNativeRoutes,
} from '../src/login-native.js';
import type { NativeCheckSurface } from '../src/login-native.js';

setUiLocale('zh');

function recordingLogger(): Logger & { lines: string[] } {
  const lines: string[] = [];
  const push = (message: string) => lines.push(message);
  return { lines, info: push, warn: push, error: push, debug: push } as never;
}

async function waitFor(condition: () => boolean, ms = 1000): Promise<void> {
  const start = Date.now();
  while (!condition()) {
    if (Date.now() - start > ms) throw new Error('waitFor: condition not met in time');
    await new Promise((resolve) => setTimeout(resolve, 5));
  }
}


interface FakeSettingsDescriptor {
  ns: string;
  value?: unknown;
  schema?: unknown;
}

function settingsOf(descriptors: FakeSettingsDescriptor[]): NativeCheckSurface['settings'] {
  return { describe: () => descriptors } as NativeCheckSurface['settings'];
}

/** rc.2 实测的引用化 schema 形状（seam-facts §5）：单一 credential-ref 叶子。 */
const DEEPSEEK_REF_SCHEMA = {
  apiKeyEnv: { type: 'string', meta: { role: 'credential-ref', default: 'DEEPSEEK_API_KEY' } },
};

const FULL_SURFACE: NativeCheckSurface = {
  llm: { listProviders: () => [{ id: 'deepseek-official' }, { id: 'deepseek-account' }] },
  authorization: { list: () => [{ key: 'llm-pi-ai/deepseek' }, { key: 'llm-pi-ai/zhipu' }, { key: 'deepseek-account-platform/default' }] },
  settings: settingsOf([{ ns: 'llm-deepseek', value: { apiKeyEnv: 'DEEPSEEK_API_KEY' } }]),
  deepseekAccount: { getState: async () => ({ status: 'signed-out' }) },
};


test('三项核对全过：映射表两行 ok，key 通道产出登录行（detail=引用名）', async () => {
  const checks = checkNativeEntries(FULL_SURFACE);
  assert.equal(checks.length, NATIVE_PROVIDER_ENTRIES.length, '两行都核对');
  assert.ok(checks.every((check) => check.ok), `全部核对通过：${JSON.stringify(checks.map((c) => c.failed))}`);
  const logger = recordingLogger();
  const result = await buildNativeLoginRows({ ...FULL_SURFACE, logger });
  assert.equal(result.disabled.length, 0);
  assert.equal(result.rows.length, 1, '本片只有 key 通道产出行（账号行由 seam flow 行承载）');
  const row = result.rows[0]!;
  assert.equal(row.kind, 'reference');
  assert.equal(row.identity.source, 'llm-deepseek');
  assert.equal(row.identity.refOrKey, 'official', '与 W5 登出官方行同构（登录/登出共用行身份）');
  assert.equal(row.detail, 'DEEPSEEK_API_KEY', '引用名进 detail（文案点明引用名的事实面）');
  assert.ok(logger.lines.length === 0, '全过时零诊断');
});

test('核对一失败（路由未注册）：key 行停用，诊断点名行与 route 字段', async () => {
  const surface: NativeCheckSurface = {
    ...FULL_SURFACE,
    llm: { listProviders: () => [{ id: 'something-else' }] },
  };
  const logger = recordingLogger();
  const result = await buildNativeLoginRows({ ...surface, logger });
  assert.equal(result.rows.length, 0, '停用：行不出现在登录列表');
  assert.deepEqual(
    result.disabled.find((entry) => entry.route === 'deepseek-official'),
    { route: 'deepseek-official', failed: ['route'] },
  );
  const diagnostics = logger.lines.join('\n');
  assert.ok(diagnostics.includes('deepseek-official'), '诊断点名失败的行');
  assert.ok(diagnostics.includes('route'), '诊断点名字段');
  assert.ok(diagnostics.includes(t('login.native.check_failed', { row: 'deepseek-official', fields: 'route' }).slice(0, 12)), '诊断走 i18n 键');
});

test('核对二失败（引用名不可得）：key 行停用，诊断点名 ref 字段', async () => {
  const surface: NativeCheckSurface = {
    ...FULL_SURFACE,
    settings: settingsOf([{ ns: 'llm-pi-ai', value: { providers: {} } }]),
  };
  const logger = recordingLogger();
  const result = await buildNativeLoginRows({ ...surface, logger });
  assert.equal(result.rows.length, 0);
  const check = result.disabled.find((entry) => entry.route === 'deepseek-official');
  assert.ok(check?.failed.includes('ref'), 'ref 字段被点名');
  assert.ok(logger.lines.join('\n').includes('ref'));
});

test('核对三失败（pi-ai 目录 id 不在）：key 行停用，诊断点名 catalog 字段', async () => {
  const surface: NativeCheckSurface = {
    ...FULL_SURFACE,
    authorization: { list: () => [{ key: 'llm-pi-ai/zhipu' }, { key: 'deepseek-account-platform/default' }] },
  };
  const logger = recordingLogger();
  const result = await buildNativeLoginRows({ ...surface, logger });
  assert.equal(result.rows.length, 0);
  const check = result.disabled.find((entry) => entry.route === 'deepseek-official');
  assert.ok(check?.failed.includes('catalog'), 'catalog 字段被点名');
  assert.ok(logger.lines.join('\n').includes('catalog'));
});


test('用户改过 apiKeyEnv：行跟随用户的值，key 臂写的是用户那个 ref', async () => {
  const surface: NativeCheckSurface = {
    ...FULL_SURFACE,
    settings: settingsOf([{ ns: 'llm-deepseek', value: { apiKeyEnv: 'PROBE_OTHER_REF' } }]),
  };
  const result = await buildNativeLoginRows({ ...surface, logger: recordingLogger() });
  assert.equal(result.rows[0]!.detail, 'PROBE_OTHER_REF', '行 detail 跟随用户改写的引用名');
  // key 臂写入目标 = 用户那个 ref（直接驱动桥的 key 臂）。
  const setCalls: Array<{ ref: string; value: string }> = [];
  const frames: Array<Record<string, unknown> & { phase?: string }> = [];
  const bridge = new LoginBridge(
    {
      pushControl: (event) => frames.push(event.payload as never),
      pushResult: () => {},
      resolveRow: () => undefined,
      settings: surface.settings,
      credentials: {
        describeRecord: async () => ({ configured: false }),
        describe: async () => ({ configured: false, source: 'file', writable: true }),
        set: async (ref, value) => {
          setCalls.push({ ref, value });
        },
      },
      logger: recordingLogger(),
      onSettled: () => () => {},
      onRecordUpdated: () => () => {},
    },
    0,
  );
  const row: LoginRow = {
    identity: { provider: 'deepseek', source: 'llm-deepseek', refOrKey: 'official' },
    kind: 'reference',
    label: 'DeepSeek',
  };
  assert.equal(bridge.begin(row), 'started');
  await waitFor(() => frames.some((frame) => frame.phase === 'prompting'));
  bridge.answer('sk-fixture-0');
  await waitFor(() => setCalls.length === 1);
  assert.equal(setCalls[0]!.ref, 'PROBE_OTHER_REF', '写入目标 = 用户改写后的引用名');
});

test('schema credential-ref 叶子 meta.default 回退生效（value 缺失时）', async () => {
  const surface: NativeCheckSurface = {
    ...FULL_SURFACE,
    settings: settingsOf([{ ns: 'llm-deepseek', schema: DEEPSEEK_REF_SCHEMA }]),
  };
  const result = await buildNativeLoginRows({ ...surface, logger: recordingLogger() });
  assert.equal(result.rows.length, 1, '回退成立 → 行仍产出');
  assert.equal(result.rows[0]!.detail, 'DEEPSEEK_API_KEY', '回退到实测默认引用名');
});


type LoginSurface = LoginSurfaceContext;

function loginSurfaceOf(
  entries: LoginSurface['authorization'],
  descriptors: FakeSettingsDescriptor[],
  records: Record<string, boolean>,
  refs: Record<string, boolean>,
): LoginSurface {
  return {
    authorization: entries,
    credentials: {
      describeRecord: async (key) => ({ configured: records[key] === true }),
      describe: async (ref) => ({
        configured: refs[ref] === true,
        source: 'file',
        writable: true,
      }),
    },
    settings: { describe: () => descriptors } as LoginSurface['settings'],
  };
}

const ACCOUNT_ENTRY = {
  key: 'deepseek-account-platform/default',
  label: 'DeepSeek',
  methods: [{ id: 'browser', label: 'browser' }],
};
const DEEPSEEK_FLOW_ENTRY = {
  key: 'llm-pi-ai/deepseek',
  label: 'DeepSeek',
  methods: [{ id: 'api-key', label: 'API key' }],
};

test('pi-ai profile 不存在：deepseek flow 行过滤，映射 key 行 + 账号行在列', async () => {
  const surface = loginSurfaceOf(
    { list: () => [DEEPSEEK_FLOW_ENTRY, ACCOUNT_ENTRY] } as LoginSurface['authorization'],
    [{ ns: 'llm-deepseek', value: { apiKeyEnv: 'DEEPSEEK_API_KEY' } }],
    {},
    {},
  );
  const rows = await buildLoginRows(surface);
  assert.ok(rows !== null);
  const ids = rows.map((row) => loginRowId(row.identity));
  assert.ok(!ids.includes(loginRowId({ provider: 'deepseek', source: 'llm-pi-ai', refOrKey: 'deepseek', method: 'api-key' })), '无 profile → flow 行过滤');
  const native = await buildNativeLoginRows({ ...FULL_SURFACE, logger: recordingLogger() });
  const merged = [...rows, ...native.rows];
  const kinds = merged.map((row) => `${row.kind}:${row.identity.source}`);
  assert.ok(kinds.includes('account:deepseek-account-platform'), '账号行在列');
  assert.ok(kinds.includes('reference:llm-deepseek'), '原生 key 行顶替');
});

test('profile 存在且不带 apiKeyEnv：flow 行保留且可登（seam begin 真发）', async () => {
  const surface = loginSurfaceOf(
    { list: () => [DEEPSEEK_FLOW_ENTRY, ACCOUNT_ENTRY] } as LoginSurface['authorization'],
    [
      { ns: 'llm-pi-ai', value: { providers: { deepseek: {} } } },
      { ns: 'llm-deepseek', value: { apiKeyEnv: 'DEEPSEEK_API_KEY' } },
    ],
    {},
    {},
  );
  const rows = await buildLoginRows(surface);
  assert.ok(rows !== null);
  const flowRow = rows.find((row) => row.kind === 'flow' && row.identity.provider === 'deepseek');
  assert.ok(flowRow !== undefined, '带 profile 不带 apiKeyEnv → flow 行保留');
  // 可登：走 seam begin（不是 key 臂）。
  const beginCalls: LoginBeginRequest[] = [];
  const bridge = new LoginBridge(
    {
      pushControl: () => {},
      pushResult: () => {},
      resolveRow: () => flowRow,
      authorization: {
        list: () => [],
        begin: async (request) => {
          beginCalls.push(request);
          return { status: 'cancelled' };
        },
        cancel: () => {},
      },
      credentials: { describeRecord: async () => ({ configured: false }) },
      logger: recordingLogger(),
      onSettled: () => () => {},
      onRecordUpdated: () => () => {},
    },
    0,
  );
  assert.equal(bridge.begin(flowRow), 'started');
  await waitFor(() => beginCalls.length === 1);
  assert.equal(beginCalls[0]!.key, 'llm-pi-ai/deepseek');
});

test('profile 带 apiKeyEnv：flow 行不出现（不跑 flow），reference 行 + 原生行并列在列', async () => {
  const surface = loginSurfaceOf(
    { list: () => [DEEPSEEK_FLOW_ENTRY, ACCOUNT_ENTRY] } as LoginSurface['authorization'],
    [
      { ns: 'llm-pi-ai', value: { providers: { deepseek: { apiKeyEnv: 'MY_DEEPSEEK_KEY' } } } },
      { ns: 'llm-deepseek', value: { apiKeyEnv: 'DEEPSEEK_API_KEY' } },
    ],
    {},
    {},
  );
  const rows = await buildLoginRows(surface);
  assert.ok(rows !== null);
  assert.ok(!rows.some((row) => row.kind === 'flow' && row.identity.provider === 'deepseek'), '带 apiKeyEnv → flow 行过滤（record 无人读，不跑 flow）');
  const piAiRef = rows.find((row) => row.kind === 'reference' && row.identity.source === 'llm-pi-ai');
  assert.equal(piAiRef?.detail, 'MY_DEEPSEEK_KEY', 'pi-ai 引用行按范围表处理');
  const native = await buildNativeLoginRows({ ...FULL_SURFACE, logger: recordingLogger() });
  const merged = [...rows, ...native.rows];
  assert.ok(merged.some((row) => row.kind === 'reference' && row.identity.source === 'llm-deepseek'), '官方 key 行独立在列');
  // DeepSeek 三行同屏：账号 + pi-ai 引用 + 官方 key。
  assert.equal(merged.filter((row) => row.identity.provider === 'deepseek').length, 3, 'DeepSeek 三行可区分共存');
});


test('差集守卫：新原生路由被点名（构造非空差集）', () => {
  const routes = ['deepseek-official', 'deepseek-account', 'acme-native'];
  const catalog = piAiCatalogIdsFromSeam([
    { key: 'llm-pi-ai/deepseek' },
    { key: 'llm-pi-ai/zhipu' },
    { key: 'deepseek-account-platform/default' },
  ]);
  assert.deepEqual(catalog, ['deepseek', 'zhipu'], '账号 flow 不算 pi-ai 目录');
  const unclaimed = unclaimedNativeRoutes(routes, catalog);
  assert.deepEqual(unclaimed, ['acme-native'], '新原生路由必须被点名——否则该断言红');
});

test('差集守卫：已知宿主形态差集为空（deepseek-official/deepseek-account 都被表登记）', () => {
  const routes = ['deepseek-official', 'deepseek-account'];
  const catalog = piAiCatalogIdsFromSeam([{ key: 'llm-pi-ai/deepseek' }]);
  assert.deepEqual(unclaimedNativeRoutes(routes, catalog), [], '账号行从映射表消失时此断言红并点名 deepseek-account');
});


test('key 行的行 id 可逆解码（登录/登出/按名命令共用）', async () => {
  const result = await buildNativeLoginRows({ ...FULL_SURFACE, logger: recordingLogger() });
  const row = result.rows[0]!;
  assert.equal(loginRowId(row.identity), 'deepseek:llm-deepseek:official:', '与登出官方行同 id（可逆解码的稳定身份）');
});
