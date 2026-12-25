/**
 * （对抗 –）原生登录面修复的：
 *
 * 「恰好一个 credential-ref」计**全部**叶子：双叶一只带 default → 官方
 *   行停用 + 诊断（修复前照常解析出那只 default 并启用该行—— 13 违背）；
 * pi-ai 的 schema 回退只认 profile 子树的 `apiKeyEnv` 叶：ns schema 里
 *   别的字段带 default 不扩散给任何 provider（修复前全树深搜会把一个
 *   default 扩散给所有 profile → key 臂写共享错误引用）；宿主实测的
 *   `{uid, refs}` 引用化形状同样成立；
 * 账号通道核对失败 → seam 产的账号行从列表摘除（路由缺失但服务+flow
 *   在场的局面；修复前行仍可登——「登录了但 /model 选不到」 9 形态）；
 * 停用有用户可见呈现：warning `command_result` 点名行与原因（不只
 *   logger、不丢 `NativeRowsResult.disabled`）；
 * flow 臂 begin 前复验行资格：profile 被外部改成带 `apiKeyEnv` / 被
 *   删 / flow key 撤registered → 不跑 flow、不写 record、给可见说明（与
 *   reference 臂的写前现读对仗）；不误伤仍合格的行；
 * 引用名按宿主语法拒绝非法生效值，不 trim 改投、不回落默认。
 */
import { test } from 'node:test';
import assert from 'node:assert/strict';
import type { Logger } from '@deepseek-ai/cordis';

import { setUiLocale, t } from '../src/i18n.js';
import { buildLoginRows, loginRowId, readNamespaceApiKeyRef, readPiAiProfiles } from '../src/login.js';
import type { LoginRow, LoginSettingsDescriptor, LoginSettingsSeam } from '../src/login.js';
import { LoginBridge } from '../src/login-bridge.js';
import {
  buildNativeLoginRows,
  checkNativeEntries,
  dropNativeDisabledRows,
  nativeDisabledNotices,
} from '../src/login-native.js';
import type { NativeCheckSurface } from '../src/login-native.js';
import type { PresentationEvent } from '../src/types.js';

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

function settingsOf(descriptors: LoginSettingsDescriptor[]): LoginSettingsSeam {
  return { describe: () => descriptors } as LoginSettingsSeam;
}


const FULL_SURFACE: NativeCheckSurface = {
  llm: { listProviders: () => [{ id: 'deepseek-official' }, { id: 'deepseek-account' }] },
  authorization: { list: () => [{ key: 'llm-pi-ai/deepseek' }, { key: 'deepseek-account-platform/default' }] },
  settings: settingsOf([{ ns: 'llm-deepseek', value: { apiKeyEnv: 'DEEPSEEK_API_KEY' } }]),
  deepseekAccount: { getState: async () => ({ status: 'signed-out' }) },
};

/** credential-ref 叶子（default 可缺席）。 */
function refLeaf(def?: string): unknown {
  return {
    type: 'string',
    meta: { role: 'credential-ref', ...(def === undefined ? {} : { default: def }) },
  };
}

/** 双叶：一只带 default、一只不带（schema 演进里合法的形状）。 */
const TWO_LEAVES_ONE_DEFAULT = {
  apiKeyEnv: refLeaf('DEEPSEEK_API_KEY'),
  legacyKeyRef: refLeaf(),
};

const OFFICIAL_ROW: LoginRow = {
  identity: { provider: 'deepseek', source: 'llm-deepseek', refOrKey: 'official' },
  kind: 'reference',
  label: 'DeepSeek',
};


test('R1 双叶一只带 default：官方行停用 + 诊断点名 ref（修复前照常启用）', async () => {
  const surface: NativeCheckSurface = {
    ...FULL_SURFACE,
    settings: settingsOf([{ ns: 'llm-deepseek', schema: TWO_LEAVES_ONE_DEFAULT }]),
  };
  const check = checkNativeEntries(surface).find((entry) => entry.entry.route === 'deepseek-official');
  assert.ok(check?.failed.includes('ref'), '引用归属不可证 → ref 核对失败（不解析出那只 default）');
  assert.equal(check?.ref, undefined, '多叶局面不产出引用名');
  const logger = recordingLogger();
  const result = await buildNativeLoginRows({ ...surface, logger });
  assert.equal(result.rows.length, 0, '行停用：不出现在登录列表');
  assert.ok(result.disabled.some((entry) => entry.route === 'deepseek-official'), '停用清单点名该行');
  assert.ok(logger.lines.join('\n').includes('ref'), '诊断点名字段');
});

test('R1 单叶语义不回归：单叶带 default 仍回退、单叶无 default 仍不猜', () => {
  assert.equal(
    readNamespaceApiKeyRef(settingsOf([{ ns: 'llm-deepseek', schema: { apiKeyEnv: refLeaf('DEEPSEEK_API_KEY') } }]), 'llm-deepseek'),
    'DEEPSEEK_API_KEY',
    '单叶带 default → 回退成立',
  );
  assert.equal(
    readNamespaceApiKeyRef(settingsOf([{ ns: 'llm-deepseek', schema: { apiKeyEnv: refLeaf() } }]), 'llm-deepseek'),
    undefined,
    '单叶无 default → 不编造',
  );
  assert.equal(
    readNamespaceApiKeyRef(
      settingsOf([{ ns: 'llm-deepseek', schema: { a: refLeaf('X'), b: refLeaf('Y') } }]),
      'llm-deepseek',
    ),
    undefined,
    '双叶都带 default → 同样不猜（计数的是叶子不是 default）',
  );
});


test('R2 ns schema 别的字段带 default：不扩散到任何 provider 的引用名', () => {
  const settings = settingsOf([
    {
      ns: 'llm-pi-ai',
      value: { providers: { acme: {}, deepseek: {} } },
      schema: {
        providers: {
          inner: {
            someOtherField: refLeaf('SHARED_API_KEY_REF'),
            apiKeyEnv: refLeaf(),
          },
        },
      },
    },
  ]);
  const profiles = readPiAiProfiles(settings);
  assert.equal(profiles.get('acme')?.apiKeyEnv, undefined, '别的字段的 default 不得成为 acme 的引用名');
  assert.equal(profiles.get('deepseek')?.apiKeyEnv, undefined, '……也不得成为 deepseek 的引用名');
});

test('R2 profile 子树的 apiKeyEnv 叶带 default：回退仍成立（朴素 inner 形状）', () => {
  const settings = settingsOf([
    {
      ns: 'llm-pi-ai',
      value: { providers: { acme: {} } },
      schema: { providers: { inner: { apiKeyEnv: refLeaf('PROFILE_SUBTREE_REF') } } },
    },
  ]);
  assert.equal(readPiAiProfiles(settings).get('acme')?.apiKeyEnv, 'PROFILE_SUBTREE_REF');
});

test('R2 宿主实测的 {uid, refs} 引用化形状：apiKeyEnv default 命中、模板内其它字段不扩散', () => {
  const settings = settingsOf([
    {
      ns: 'llm-pi-ai',
      value: { providers: { acme: {} } },
      schema: {
        uid: 1,
        refs: {
          1: { type: 'object', dict: { providers: 2 } },
          2: { type: 'dict', inner: 3 },
          3: { type: 'object', dict: { apiKeyEnv: 4, note: 5 } },
          4: refLeaf('PROFILE_REF'),
          5: refLeaf('MUST_NOT_SPREAD'),
        },
      },
    },
  ]);
  assert.equal(readPiAiProfiles(settings).get('acme')?.apiKeyEnv, 'PROFILE_REF', 'profile 子树内 apiKeyEnv 叶的 default 命中');
});


const ACCOUNT_ROW: LoginRow = {
  identity: { provider: 'deepseek', source: 'deepseek-account-platform', refOrKey: 'default', method: 'browser' },
  kind: 'account',
  label: 'DeepSeek',
};
const OTHER_ROW: LoginRow = {
  identity: { provider: 'acme', source: 'llm-pi-ai', refOrKey: 'acme', method: 'api-key' },
  kind: 'flow',
  label: 'acme',
};

test('R3 路由缺失但服务+flow 在场：账号行被摘除（诊断仍响亮点名）', async () => {
  const surface: NativeCheckSurface = {
    ...FULL_SURFACE,
    llm: { listProviders: () => [{ id: 'deepseek-official' }] },
  };
  const logger = recordingLogger();
  const native = await buildNativeLoginRows({ ...surface, logger });
  const accountDisabled = native.disabled.find((entry) => entry.route === 'deepseek-account');
  assert.ok(accountDisabled?.failed.includes('route'), '路由核对失败被点名');
  const kept = dropNativeDisabledRows([ACCOUNT_ROW, OTHER_ROW], native.disabled);
  assert.ok(
    !kept.some((row) => row.kind === 'account' && row.identity.source === 'deepseek-account-platform'),
    '账号行从列表摘除——不可登（修复前仍可登）',
  );
  assert.ok(kept.some((row) => row.identity.provider === 'acme'), '别的行不受牵连');
  assert.ok(logger.lines.join('\n').includes('deepseek-account'), '响亮诊断保留');
});

test('R3 核对全过时零摘除（不动好行）', async () => {
  const native = await buildNativeLoginRows({ ...FULL_SURFACE, logger: recordingLogger() });
  assert.equal(native.disabled.length, 0);
  const rows = dropNativeDisabledRows([ACCOUNT_ROW, OTHER_ROW], native.disabled);
  assert.deepEqual(rows.map((row) => loginRowId(row.identity)), [loginRowId(ACCOUNT_ROW.identity), loginRowId(OTHER_ROW.identity)]);
});


test('R4 停用折成 warning 通知：点名行与原因字段（接线层不再丢弃 disabled）', async () => {
  const surface: NativeCheckSurface = {
    ...FULL_SURFACE,
    llm: { listProviders: () => [{ id: 'deepseek-account' }] },
  };
  const native = await buildNativeLoginRows({ ...surface, logger: recordingLogger() });
  assert.ok(native.disabled.length > 0, '构造出停用局面（官方行 route 不在）');
  const notices = nativeDisabledNotices(native.disabled);
  assert.equal(notices.length, native.disabled.length, '每条停用一条可见通知');
  const official = notices.find((notice) => notice.text.includes('deepseek-official'));
  assert.ok(official !== undefined, '通知点名被停用的行');
  assert.ok(official.text.includes('route'), '通知点名原因字段');
  assert.equal(official.outcome, 'warning', '可见呈现走 warning command_result，不是只进日志');
  assert.equal(official.text, t('login.native.check_failed', { row: 'deepseek-official', fields: 'route' }), '文案即停用诊断（与日志同键）');
});

// 启动前重新核对资格。

interface FlowHarness {
  bridge: LoginBridge;
  frames: Array<Record<string, unknown> & { phase?: string }>;
  results: Array<{ text: string; outcome?: string }>;
  beginCalls: unknown[];
  recordWrites: string[];
}

function flowHarness(options: { providers: unknown; seamKeys?: string[] }): FlowHarness {
  const frames: Array<Record<string, unknown> & { phase?: string }> = [];
  const results: Array<{ text: string; outcome?: string }> = [];
  const beginCalls: unknown[] = [];
  const recordWrites: string[] = [];
  const bridge = new LoginBridge(
    {
      pushControl: (event: PresentationEvent) => frames.push(event.payload as never),
      pushResult: (text, outcome) => results.push({ text, ...(outcome === undefined ? {} : { outcome }) }),
      resolveRow: () => undefined,
      authorization: {
        list: () => (options.seamKeys ?? ['llm-pi-ai/deepseek']).map((key) => ({ key, label: key, methods: [] })),
        begin: async (request) => {
          beginCalls.push(request);
          return { status: 'cancelled' };
        },
        cancel: () => {},
      },
      credentials: {
        describeRecord: async () => ({ configured: false }),
        // record 写入的反证收集器（不写孤儿 record）。
        modifyRecord: async (key: string) => {
          recordWrites.push(key);
          return {} as never;
        },
        deleteRecord: async () => {},
      } as never,
      settings: settingsOf([{ ns: 'llm-pi-ai', value: { providers: options.providers } }]),
      logger: recordingLogger(),
      onSettled: () => () => {},
      onRecordUpdated: () => () => {},
    },
    0,
  );
  return { bridge, frames, results, beginCalls, recordWrites };
}

const DEEPSEEK_FLOW_ROW: LoginRow = {
  identity: { provider: 'deepseek', source: 'llm-pi-ai', refOrKey: 'deepseek', method: 'api-key' },
  kind: 'flow',
  label: 'DeepSeek',
};

function settledOf(h: FlowHarness): { outcome: string; message: string; tone: string } {
  return (h.frames.find((frame) => frame.phase === 'closed') as FrameView).settled!;
}

interface FrameView {
  phase?: string;
  settled?: { outcome: string; message: string; tone: string };
}

test('R5 列表打开后 profile 被改成带 apiKeyEnv：不跑 flow、不写 record、给可见说明', async () => {
  const h = flowHarness({ providers: { deepseek: { apiKeyEnv: 'LATE_BOUND_REF' } } });
  assert.equal(h.bridge.begin(DEEPSEEK_FLOW_ROW), 'started');
  await waitFor(() => h.frames.some((frame) => frame.phase === 'closed'));
  assert.deepEqual(h.beginCalls, [], '不发 seam begin（不跑 flow）');
  assert.deepEqual(h.recordWrites, [], '零 record 写入（不写孤儿 record）');
  const settled = settledOf(h);
  assert.equal(settled.message, t('login.list.stale'), '说明「列表已过期，请重新打开」');
  assert.equal(settled.tone, 'neutral', '中性，不上错误色');
  assert.equal(settled.outcome, 'failed');
  assert.equal(h.results.at(-1)!.text, t('login.list.stale'), '用户可见的说明（command_result）');
});

test('R5 DeepSeek profile 被删（双轴本该换账号行顶替）：同样拒绝跑 flow', async () => {
  const h = flowHarness({ providers: {} });
  assert.equal(h.bridge.begin(DEEPSEEK_FLOW_ROW), 'started');
  await waitFor(() => h.frames.some((frame) => frame.phase === 'closed'));
  assert.deepEqual(h.beginCalls, []);
  assert.deepEqual(h.recordWrites, []);
  assert.equal(settledOf(h).message, t('login.list.stale'));
});

test('R5 flow key 已从 seam 撤registered（注册表非空可见）：拒绝跑 flow', async () => {
  // 注册表可见（别家 flow 还在）而本行 flow key 不在 → 确证过期。
  const h = flowHarness({ providers: { deepseek: {} }, seamKeys: ['llm-pi-ai/zhipu'] });
  assert.equal(h.bridge.begin(DEEPSEEK_FLOW_ROW), 'started');
  await waitFor(() => h.frames.some((frame) => frame.phase === 'closed'));
  assert.deepEqual(h.beginCalls, []);
  assert.equal(settledOf(h).message, t('login.list.stale'));
});

test('R5 注册表不可观测（空表）不拦：交给 begin 的真实结果', async () => {
  // 空注册表 = 在场性不可证（降级组合/假体），资格未确证变化 → 照常发起。
  const h = flowHarness({ providers: { deepseek: {} }, seamKeys: [] });
  assert.equal(h.bridge.begin(DEEPSEEK_FLOW_ROW), 'started');
  await waitFor(() => h.beginCalls.length === 1);
  const allOut = JSON.stringify(h.frames) + JSON.stringify(h.results);
  assert.ok(!allOut.includes('过期'), '不出现「列表已过期」的提前结算');
});

test('R5 不误伤：profile 存在且不带 apiKeyEnv → flow 照常发起', async () => {
  const h = flowHarness({ providers: { deepseek: {} } });
  assert.equal(h.bridge.begin(DEEPSEEK_FLOW_ROW), 'started');
  await waitFor(() => h.beginCalls.length === 1);
  assert.equal((h.beginCalls[0] as { key: string }).key, 'llm-pi-ai/deepseek', '资格未变 → 照常 begin');
  const allOut = JSON.stringify(h.frames) + JSON.stringify(h.results);
  assert.ok(!allOut.includes('过期'), '未过期不出现「列表已过期」的提前结算');
});

test('R5 settings 不可观测（缺席）不拦：交给 begin 的真实结果', async () => {
  // 与既有 native-provider 假体同构（bridge 未注入 settings）——profile 状态
  // 不可证 ≠ 过期，照常发起（拦错一次 = 挡掉用户明确要的登录）。
  const frames: Array<Record<string, unknown> & { phase?: string }> = [];
  const beginCalls: unknown[] = [];
  const bridge = new LoginBridge(
    {
      pushControl: (event: PresentationEvent) => frames.push(event.payload as never),
      pushResult: () => {},
      resolveRow: () => undefined,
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
  assert.equal(bridge.begin(DEEPSEEK_FLOW_ROW), 'started');
  await waitFor(() => beginCalls.length === 1);
  assert.ok(!JSON.stringify(frames).includes('过期'), 'settings 缺席不判过期');
});


test('W19 空白填充引用名：停用与诊断，零 prompt/零 set（不 trim 改投）', async () => {
  const surface: NativeCheckSurface = {
    ...FULL_SURFACE,
    settings: settingsOf([{ ns: 'llm-deepseek', value: { apiKeyEnv: '  PADDED_REF  ' } }]),
  };
  assert.equal(readNamespaceApiKeyRef(surface.settings, 'llm-deepseek'), undefined, '非法生效值不规范化');
  const piAiSettings = settingsOf([{ ns: 'llm-pi-ai', value: { providers: { acme: { apiKeyEnv: '  PADDED_PI_REF ' } } } }]);
  assert.equal(readPiAiProfiles(piAiSettings).get('acme')?.refInvalid, true, '非法绑定仍遮蔽 record');
  const result = await buildNativeLoginRows({ ...surface, logger: recordingLogger() });
  assert.equal(result.rows.length, 0, '非法行不得出现');
  assert.ok(nativeDisabledNotices(result.disabled)[0]!.text.includes('非法字符'), '诊断点明语法原因');
  const setCalls: Array<{ ref: string; value: string }> = [];
  const frames: Array<Record<string, unknown> & { phase?: string }> = [];
  const bridge = new LoginBridge(
    {
      pushControl: (event: PresentationEvent) => frames.push(event.payload as never),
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
  assert.equal(bridge.begin(OFFICIAL_ROW), 'started');
  await waitFor(() => frames.some((frame) => frame.phase === 'closed'));
  assert.equal(frames.some((frame) => frame.phase === 'prompting'), false, '不向非法目标发题');
  bridge.answer('sk-fixture-0');
  assert.deepEqual(setCalls, [], '不能写原值，也不能 trim 改投');
});

test('W19 纯空白引用名：显式非法值 → 官方行停用 + 可见诊断', async () => {
  const surface: NativeCheckSurface = {
    ...FULL_SURFACE,
    settings: settingsOf([{ ns: 'llm-deepseek', value: { apiKeyEnv: '   ' } }]),
  };
  const logger = recordingLogger();
  const result = await buildNativeLoginRows({ ...surface, logger });
  assert.equal(result.rows.length, 0, '行停用：不写空/空白 ref');
  const check = result.disabled.find((entry) => entry.route === 'deepseek-official');
  assert.ok(check?.failed.includes('ref'), 'ref 核对失败被点名');
  const notices = nativeDisabledNotices(result.disabled);
  assert.equal(notices.length, 1, '停用有可见呈现');
  assert.ok(notices[0]!.text.includes('deepseek-official'), '可见诊断点名该行');
});


test('W19 显式非法引用不能由 schema default 救活；合法宿主 REF_PATTERN 保留', async () => {
  for (const value of ['  REF  ', '   ', '', 'bad-ref', '1REF', 'REF/X', null, 3]) {
    const surface: NativeCheckSurface = {
      ...FULL_SURFACE,
      settings: settingsOf([{ ns: 'llm-deepseek', value: { apiKeyEnv: value }, schema: { apiKeyEnv: refLeaf('DEFAULT_REF') } }]),
    };
    const result = await buildNativeLoginRows({ ...surface, logger: recordingLogger() });
    assert.equal(result.rows.length, 0, `invalid value ${JSON.stringify(value)} must not fall back`);
    assert.equal(result.disabled[0]?.refInvalid, true);
    assert.ok(nativeDisabledNotices(result.disabled)[0]!.text.includes('非法字符'));
  }
  const surface = { ...FULL_SURFACE, settings: settingsOf([{ ns: 'llm-deepseek', value: { apiKeyEnv: '_VALID_Ref2' } }]) };
  assert.equal((await buildNativeLoginRows({ ...surface, logger: recordingLogger() })).rows[0]?.detail, '_VALID_Ref2');
});

test('W19 pi-ai 非法引用停用且不退回 flow/record；诊断经现有 notice 通道', async () => {
  const settings = settingsOf([{ ns: 'llm-pi-ai', value: { providers: { acme: { apiKeyEnv: '  PADDED_REF  ' } } } }]);
  const rows = await buildLoginRows({ settings, authorization: { list: () => [{ key: 'llm-pi-ai/acme', label: 'Acme', methods: [{ id: 'api-key', label: 'Key' }] }] } });
  assert.deepEqual(rows, [], '不能将非法引用视为不存在而运行 flow');
  const result = await buildNativeLoginRows({ ...FULL_SURFACE, settings, logger: recordingLogger() });
  const disabled = result.disabled.find((row) => row.route === 'llm-pi-ai/acme');
  assert.equal(disabled?.refInvalid, true);
  assert.ok(nativeDisabledNotices([disabled!])[0]!.text.includes('llm-pi-ai/acme'));
});
